//! The Processes page: everything set up to run on each machine, each
//! under the project that owns it, what failed first. A row's menu starts,
//! stops or restarts a service, or runs a timer's job now; a service that
//! holds terminal sessions is never stopped from here.
//!
//! Processes are read as the page comes forward, when a node comes into
//! reach, on Refresh, and after an action until it settles; nothing reads
//! on a timer. Beside them stand the machine's events ([`events`]), read
//! at the same times; an event's card reads the last lines its service
//! logged, never a private workspace's: its units show by name, state and
//! description alone.

mod events;
mod store;
mod view;

use ahjo_app_kit::{
    Ask, Host, Page, ask::Answers, frame::Status, hub::now_ms, link::client::LinkState, popup,
    widgets::cursor,
};
use ahjo_core::{Error, NodeId, TypedCommand};
use ahjo_host_contract::commands::{
    ProcessActed, ProcessList, ProcessRestart, ProcessShow, ProcessStart, ProcessStop,
};
use gpui::{App, Context, FocusHandle, KeyDownEvent, ScrollHandle, Window};
use std::collections::HashSet;
use std::time::Duration;

use store::{Change, Ended, Processes};

/// A row: its node and its process's id.
pub(crate) type Row = (String, String);

pub struct ProcessesPage {
    pub(crate) host: Host,
    pub(crate) processes: Processes,
    /// The row the keys are on.
    chosen: Option<Row>,
    pub(crate) shown: bool,
    pub(crate) focus: FocusHandle,
    pub(crate) scroll: ScrollHandle,
    /// The chosen row is to be brought into view as it is next drawn.
    pub(crate) reveal: bool,
    /// The menu a key opens, against the chosen row.
    pub(crate) opener: popup::Opener,
    /// Cards whose processes set up but off are shown: node and card.
    pub(crate) unfolded: HashSet<(String, String)>,
    /// A process another page asked to see (its node, its id or a unit of
    /// it), waiting for the node's processes to be read.
    pending_reveal: Option<(Option<String>, String)>,
    /// The events beside the processes.
    pub(crate) events: events::Events,
}

impl ProcessesPage {
    pub fn new(host: Host, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let events = events::Events::new(window, cx);
        Self {
            events,
            host,
            processes: Processes::default(),
            chosen: None,
            shown: false,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            reveal: false,
            opener: popup::Opener::default(),
            unfolded: HashSet::new(),
            pending_reveal: None,
        }
    }

    /// The row the keys are on, while its node is here.
    pub(crate) fn chosen(&self, cx: &App) -> Option<Row> {
        let nodes = self.host.nodes(cx);
        self.chosen
            .clone()
            .filter(|(n, _)| nodes.iter().any(|node| node.id.as_str() == n))
    }

    fn ask<C: TypedCommand>(
        &mut self,
        node: NodeId,
        input: C,
        done: impl FnOnce(&mut Self, Result<C::Output, Error>, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let asked = self.host.call::<C>(node, input, cx);
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |s, cx| done(s, answer, cx));
        })
        .detach();
    }

    /// Reads every node's processes, and what happened on it.
    pub(crate) fn read_all(&mut self, cx: &mut Context<Self>) {
        for node in self.host.nodes(cx) {
            self.read(node.id.as_str(), cx);
            self.read_events_of(node.id.as_str(), cx);
        }
    }

    fn read(&mut self, node: &str, cx: &mut Context<Self>) {
        let state = self.processes.nodes.entry(node.to_string()).or_default();
        if state.reading {
            state.reread = true;
            return;
        }
        state.reading = true;
        let at = node.to_owned();
        self.ask(
            NodeId(at.clone()),
            ProcessList {},
            move |s, answer, cx| {
                let state = s.processes.nodes.entry(at.clone()).or_default();
                state.listed(answer, now_ms());
                if std::mem::take(&mut state.reread) {
                    s.read(&at, cx);
                }
                s.reveal_pending(cx);
                cx.notify();
            },
            cx,
        );
    }

    /// Shows the process another page asked for, named by its id or by a
    /// unit of it (a timer's service), once its node's processes are read;
    /// until then the ask waits. One no process has is said so.
    fn reveal_pending(&mut self, cx: &mut Context<Self>) {
        let Some((node, id)) = self.pending_reveal.clone() else {
            return;
        };
        let nodes = &self.processes.nodes;
        let asked = nodes
            .iter()
            .filter(|(n, _)| node.as_ref().is_none_or(|node| node == *n));
        if let Some(row) = asked
            .clone()
            .find_map(|(n, s)| s.owner(&id).map(|p| (n.clone(), p.id.clone())))
        {
            self.pending_reveal = None;
            // A process folded away as off is shown to be revealed.
            if let Some(p) = self.processes.process(&row.0, &row.1)
                && p.off
            {
                let card = store::Card::of(p).key();
                self.unfolded.insert((row.0.clone(), card));
            }
            self.chosen = Some(row);
            self.reveal = true;
            cx.notify();
        } else if node
            .as_ref()
            .map_or(!nodes.is_empty(), |n| nodes.contains_key(n))
            && asked.clone().all(|(_, s)| !s.reading)
        {
            self.pending_reveal = None;
            // Absent only from a list that came back: a node whose list was
            // refused may well have it.
            let unread = asked
                .filter(|(_, s)| s.list.is_none())
                .find_map(|(_, s)| s.error.clone());
            let message = match unread {
                Some(error) => {
                    format!("Could not find {id}: the processes were not read ({error})")
                }
                None => format!("No process on this machine is {id}"),
            };
            self.host.report(Status::failure(message), cx);
        }
    }

    pub(crate) fn act(&mut self, node: &str, id: &str, change: Change, cx: &mut Context<Self>) {
        let n = self.processes.nodes.entry(node.to_owned()).or_default();
        if n.changing.contains_key(id) {
            return;
        }
        n.changing.insert(id.to_owned(), change);
        n.failures.remove(id);
        n.unsettled.remove(id);
        let (at, row) = (node.to_owned(), id.to_owned());
        let node_id = NodeId(at.clone());
        let id = row.clone();
        let asked = match change {
            Change::Start => self
                .host
                .call::<ProcessStart>(node_id, ProcessStart { id }, cx),
            Change::Stop => self
                .host
                .call::<ProcessStop>(node_id, ProcessStop { id }, cx),
            Change::Restart => self
                .host
                .call::<ProcessRestart>(node_id, ProcessRestart { id }, cx),
        };
        cx.spawn(async move |this, cx| {
            let answer: Result<ProcessActed, Error> = asked.await;
            let _ = this.update(cx, |s, cx| {
                let n = s.processes.nodes.entry(at.clone()).or_default();
                match n.answered(&row, change, answer) {
                    Ended::Failed(message) => {
                        s.host.report(Status::failure(message), cx);
                        // The failed command carries its reason; read
                        // where it ended.
                        s.read(&at, cx);
                    }
                    Ended::Done | Ended::Elsewhere => {
                        let shown = n.row(&row).map(|p| (p.name.clone(), p.state.word()));
                        if let Some((name, state)) = shown {
                            s.host.report(Status::new(format!("{name}: {state}")), cx);
                        }
                        // A list read under way when it answered would
                        // land older than the answer: one more after it.
                        s.read(&at, cx);
                    }
                    Ended::Follow => s.follow(at.clone(), row.clone(), 0, cx),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Reads one process again after an action whose end is not known,
    /// further apart each time, until it settles.
    fn follow(&mut self, node: String, id: String, read: usize, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(store::FOLLOW[read]))
                .await;
            let _ = this.update(cx, |s, cx| {
                let at = node.clone();
                s.ask(
                    NodeId(node),
                    ProcessShow { id: id.clone() },
                    move |s, answer, cx| {
                        let last = read + 1 == store::FOLLOW.len();
                        let clock = ahjo_app_kit::clock::hhmm(now_ms());
                        if s.processes
                            .nodes
                            .entry(at.clone())
                            .or_default()
                            .followed(&id, answer, last, &clock)
                        {
                            s.follow(at, id, read + 1, cx);
                        }
                        cx.notify();
                    },
                    cx,
                );
            });
        })
        .detach();
    }

    /// Every row the keys reach, in the page's order.
    fn order(&self, cx: &App) -> Vec<Row> {
        let mut out = vec![];
        for node in self.host.nodes(cx) {
            let id = node.id.to_string();
            let Some(list) = self.processes.nodes.get(&id).and_then(|n| n.list.as_ref()) else {
                continue;
            };
            for card in store::cards(list) {
                let open = self.unfolded.contains(&(id.clone(), card.card.key()));
                let off = card.off.iter().filter(|_| open);
                for p in card.shown.iter().chain(off) {
                    out.push((id.clone(), p.id.clone()));
                }
            }
        }
        out
    }

    pub(crate) fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        if let Some(step) = cursor::Step::of_key(
            &event.keystroke.key,
            cursor::page_rows(self.scroll.bounds().size.height),
        ) {
            let order = self.order(cx);
            let at = self.chosen(cx);
            if let Some(to) = cursor::step(&order, at.as_ref(), step) {
                self.chosen = Some(to);
                self.reveal = true;
            }
        } else if event.keystroke.key == "enter" {
            let Some((node, id)) = self.chosen(cx) else {
                return;
            };
            let rows = self.menu(&node, &id, cx);
            let page = cx.entity().downgrade();
            let missed = page.clone();
            self.opener.when_drawn(
                cx,
                move |spot, _, cx| {
                    let _ = page.update(cx, |p, cx| p.host.menu_keyed(rows, spot, cx));
                },
                move |cx| {
                    let _ = missed.update(cx, |p, cx| {
                        p.host
                            .report(Status::failure("No menu: the row was not drawn."), cx)
                    });
                },
            );
        } else if event.keystroke.key == "escape" && self.chosen.is_some() {
            self.chosen = None;
        } else {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Page for ProcessesPage {
    const ID: &'static str = "processes";
    const TITLE: &'static str = "Processes";
    const F_KEY: Option<u8> = Some(7);
    const AREA: Option<&'static str> = Some("host");
    const ANSWERS: &'static [Answers] = &[Answers::Reveal("service")];

    fn focus(&self, _: &App) -> Option<FocusHandle> {
        Some(self.focus.clone())
    }

    fn shown(&mut self, shown: bool, _: &mut Window, cx: &mut Context<Self>) {
        self.shown = shown;
        if shown {
            self.read_all(cx);
        } else {
            self.opener.cancel(cx);
        }
    }

    fn answer(&mut self, ask: Ask, _: &'static str, _: &mut Window, cx: &mut Context<Self>) {
        let Ask::Reveal { id, node, .. } = ask else {
            return;
        };
        self.pending_reveal = Some((node.map(|n| n.to_string()), id));
        self.reveal_pending(cx);
    }

    fn link(
        &mut self,
        node: &NodeId,
        state: Option<LinkState>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.shown && state == Some(LinkState::Open) {
            self.read(node.as_str(), cx);
            self.read_events_of(node.as_str(), cx);
        }
    }
}
