//! The nodes on the Settings page: a row for each address in the settings,
//! with a switch, the name the user gives it and the address, and a field
//! at the foot that adds one. The first is the app's own node and stays.
//! A node's name is kept with the node, so it is typed once the node has
//! answered.

use crate::settings_page::node_address;
use ahjo_app_kit::Hub;
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::settings::{self, Settings};
use ahjo_app_kit::theme::{size, theme};
use ahjo_app_kit::widgets::field::{FieldEvent, TextField};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::pane;
use gpui::{AppContext, Context, Entity, SharedString, Subscription, Window, div, prelude::*, px};

/// The least a field has before its row takes another line.
const FIELD_LEAST: f32 = 160.;
/// Wide enough for "Not answering" on one line.
const STATE_W: f32 = 104.;

pub(crate) struct NodesTable {
    hub: Entity<Hub>,
    /// The first node's address, which the page itself keeps.
    first: Entity<TextField>,
    rows: Vec<Row>,
    adding: Entity<TextField>,
    /// Why what was typed is not an address to add.
    refused: Option<String>,
    _subscriptions: [Subscription; 2],
}

/// One node's row; its fields last showed `address` and `named`.
struct Row {
    address: String,
    named: String,
    name: Entity<TextField>,
    /// `None` for the first, whose field is the page's.
    at: Option<Entity<TextField>>,
    _typed: Vec<Subscription>,
}

/// The id of the node that last answered at `address`.
fn node_at(settings: &Settings, address: &str) -> Option<String> {
    (settings.nodes.iter())
        .find(|(_, known)| known.address == address)
        .map(|(node, _)| node.clone())
}

fn name_at(settings: &Settings, address: &str) -> String {
    node_at(settings, address)
        .and_then(|node| Some(settings.nodes.get(&node)?.name.clone()))
        .unwrap_or_default()
}

impl NodesTable {
    pub(crate) fn new(hub: Entity<Hub>, first: Entity<TextField>, cx: &mut Context<Self>) -> Self {
        let adding = cx.new(|cx| TextField::new(cx, "Another node, as http://host:port"));
        let _subscriptions = [
            cx.subscribe(&adding, |table, _, event: &FieldEvent, cx| match event {
                FieldEvent::Submit => table.add(cx),
                FieldEvent::Changed => {
                    table.refused = None;
                    cx.notify();
                }
                _ => {}
            }),
            // A node answered, went, or is called something else.
            cx.observe(&hub, |table, _, cx| table.refresh(false, cx)),
        ];
        let mut table = Self {
            hub,
            first,
            rows: vec![],
            adding,
            refused: None,
            _subscriptions,
        };
        table.refresh(true, cx);
        table
    }

    /// The rows show what is kept now; a field being typed in keeps what
    /// was typed unless `drafts`.
    pub(crate) fn refresh(&mut self, drafts: bool, cx: &mut Context<Self>) {
        let settings = &self.hub.read(cx).settings;
        let kept: Vec<(String, String)> = (settings.addresses())
            .map(|address| (address.clone(), name_at(settings, address)))
            .collect();
        let same = kept.len() == self.rows.len()
            && (kept.iter().zip(&self.rows)).all(|((address, _), row)| *address == row.address);
        if !same {
            self.rows = (kept.into_iter().enumerate())
                .map(|(i, (address, named))| Self::row(i, address, named, cx))
                .collect();
        } else {
            for ((address, named), row) in kept.into_iter().zip(&mut self.rows) {
                if drafts || row.name.read(cx).text == row.named {
                    row.name.update(cx, |f, cx| {
                        if f.text != named {
                            f.set(&named, false, cx)
                        }
                    });
                }
                if drafts && let Some(at) = &row.at {
                    at.update(cx, |f, cx| {
                        if f.text != address {
                            f.set(&address, false, cx)
                        }
                    });
                }
                row.named = named;
            }
        }
        cx.notify();
    }

    fn row(i: usize, address: String, named: String, cx: &mut Context<Self>) -> Row {
        let field = |label: &'static str, text: &str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut field = TextField::new(cx, label);
                field.set(text, false, cx);
                field
            })
        };
        let name = field("Name", &named, cx);
        let at = (i > 0).then(|| field("Address", &address, cx));
        let mut _typed = vec![cx.subscribe(&name, {
            let address = address.clone();
            move |table, field, event: &FieldEvent, cx| {
                if let FieldEvent::Changed = event {
                    let name = field.read(cx).text.trim().to_string();
                    table.rename(&address, name, cx);
                }
            }
        })];
        if let Some(at) = &at {
            _typed.push(cx.subscribe(at, {
                let address = address.clone();
                move |table, field, event: &FieldEvent, cx| {
                    if let FieldEvent::Submit = event {
                        let typed = field.read(cx).text.clone();
                        table.readdress(&address, &typed, cx);
                    }
                }
            }));
        }
        Row {
            address,
            named,
            name,
            at,
            _typed,
        }
    }

    /// Changes the settings and follows the nodes they then name.
    fn keep(&mut self, change: impl FnOnce(&mut Settings), cx: &mut Context<Self>) {
        self.hub.update(cx, |hub, cx| {
            change(&mut hub.settings);
            hub.connect(cx);
            hub.save(cx);
        });
        self.refresh(false, cx);
    }

    fn rename(&mut self, address: &str, name: String, cx: &mut Context<Self>) {
        if name == name_at(&self.hub.read(cx).settings, address) {
            return;
        }
        self.keep(
            |settings| {
                if let Some(node) = node_at(settings, address)
                    && let Some(known) = settings.nodes.get_mut(&node)
                {
                    known.name = name;
                }
            },
            cx,
        );
    }

    /// `typed` as an address no row has yet; says why when it is not one.
    fn read(&mut self, typed: &str, cx: &mut Context<Self>) -> Option<String> {
        let read = match node_address(typed) {
            Ok(address) if (self.hub.read(cx).settings.addresses()).any(|a| *a == address) => {
                Err(format!("{address} is listed already."))
            }
            read => read,
        };
        cx.notify();
        read.map_err(|why| self.refused = Some(why)).ok()
    }

    fn readdress(&mut self, address: &str, typed: &str, cx: &mut Context<Self>) {
        self.refused = None;
        if typed.trim() == address {
            return;
        }
        let Some(to) = self.read(typed, cx) else {
            return;
        };
        self.keep(
            |settings| {
                if settings.off.remove(address) {
                    settings.off.insert(to.clone());
                }
                for other in &mut settings.others {
                    if other == address {
                        other.clone_from(&to);
                    }
                }
            },
            cx,
        );
    }

    fn add(&mut self, cx: &mut Context<Self>) {
        self.refused = None;
        let typed = self.adding.read(cx).text.clone();
        if typed.trim().is_empty() {
            return;
        }
        let Some(address) = self.read(&typed, cx) else {
            return;
        };
        self.adding.update(cx, |f, cx| f.set("", false, cx));
        self.keep(|settings| settings.others.push(address), cx);
    }

    fn remove(&mut self, address: &str, cx: &mut Context<Self>) {
        self.keep(
            |settings| {
                settings.others.retain(|other| other != address);
                settings.off.remove(address);
            },
            cx,
        );
    }

    fn switch(&mut self, address: &str, on: bool, cx: &mut Context<Self>) {
        self.keep(
            |settings| {
                if on {
                    settings.off.remove(address);
                } else {
                    settings.off.insert(address.to_string());
                }
            },
            cx,
        );
    }
}

impl Render for NodesTable {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let hub = self.hub.read(cx);
        let on: Vec<String> = hub
            .settings
            .dials()
            .into_iter()
            .map(|d| d.address)
            .collect();
        let mut rows = vec![];
        for (i, row) in self.rows.iter().enumerate() {
            let address = row.address.clone();
            let is_on = on.contains(&address);
            let client = hub.fleet.clients().iter().find(|c| c.base == address);
            let (words, colour) = match client.filter(|_| is_on).map(|c| c.state) {
                None => ("Off", t.dim),
                Some(LinkState::Open) => ("Connected", t.text2),
                Some(LinkState::Connecting) => ("Connecting…", t.dim),
                Some(LinkState::Lost) => ("Not answering", t.error),
                Some(LinkState::Refused) => ("Refused", t.error),
            };
            let why = client
                .filter(|c| c.state == LinkState::Refused)
                .and_then(|c| c.reason.clone());
            let known = node_at(&hub.settings, &address);
            // What it is called while the user has given it no name.
            let reported = known
                .as_ref()
                .filter(|_| row.named.is_empty())
                .map(|node| settings::label(&hub.settings.nodes, node));
            // The app always follows one.
            let is_last = is_on && on.len() == 1;
            let selector = format!("node-{i}-switch");
            let mut switch = kit::toggle(&t, SharedString::from(selector.clone()), is_on)
                .debug_selector(move || selector);
            if is_last {
                switch = switch.opacity(0.5).tooltip(kit::tip("One node stays on"));
            } else {
                let address = address.clone();
                switch = switch.on_click(
                    cx.listener(move |table, _, _, cx| table.switch(&address, !is_on, cx)),
                );
            }
            let cell = |label: &'static str, field: Entity<TextField>, selector: String| {
                div()
                    .flex_grow(1.)
                    .flex_basis(px(FIELD_LEAST))
                    .min_w_0()
                    .debug_selector(move || selector)
                    .child(pane::meta(&t, label, None))
                    .child(field)
            };
            let name = match &reported {
                Some(reported) => pane::meta(&t, format!("Now {reported}"), Some(t.dim)),
                None => div(),
            };
            let at = row.at.clone().unwrap_or_else(|| self.first.clone());
            let at_selector = match i {
                0 => format!("setting-app-node:{}", at.read(cx).text),
                _ => format!("node-{i}-address"),
            };
            let state = format!("node-{i}-state:{words}");
            let removes = row.at.is_some().then(|| {
                let selector = format!("node-{i}-remove");
                let address = address.clone();
                pane::act(&t, SharedString::from(selector.clone()), "Remove")
                    .debug_selector(move || selector)
                    .on_click(cx.listener(move |table, _, _, cx| table.remove(&address, cx)))
            });
            rows.push(
                div()
                    .w_full()
                    .pb(px(size::HEAD_GAP))
                    .border_b_1()
                    .border_color(t.rule())
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_end()
                            .gap(px(size::HEAD_GAP))
                            .child(switch)
                            .when(known.is_some(), |d| {
                                d.child(cell("Name", row.name.clone(), format!("node-{i}-name")))
                            })
                            .child(cell("Address", at.clone(), at_selector))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(STATE_W))
                                    .debug_selector(move || state)
                                    .child(pane::meta(&t, words, Some(colour))),
                            )
                            .children(removes),
                    )
                    .child(name)
                    .children(why.map(|why| kit::note(&t, why, Some(t.error)))),
            );
        }
        div()
            .w_full()
            .flex()
            .flex_col()
            .pt(px(size::HEAD_GAP))
            .gap(px(size::HEAD_GAP))
            .children(rows)
            .children(self.refused.clone().map(|why| {
                div()
                    .debug_selector(|| "node-refused".into())
                    .child(kit::note(&t, why, Some(t.error)))
            }))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(size::HEAD_GAP))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .debug_selector(|| "node-new".into())
                            .child(self.adding.clone()),
                    )
                    .child(
                        kit::button(&t, "node-add", "Add", Kind::Plain)
                            .debug_selector(|| "node-add".into())
                            .on_click(cx.listener(|table, _, _, cx| table.add(cx))),
                    ),
            )
    }
}
