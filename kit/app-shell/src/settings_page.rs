//! The Settings page: the shell's own settings (the node, the shortcuts),
//! then the settings each registered page declares ([`Page::SETTINGS`]),
//! one group each in the list, and the connected node's configuration.
//! Settings is not an area: what is listed comes from the pages, and a
//! change goes into the declaring page's section, which then hears
//! [`Page::settings_changed`]. The node's configuration (`config show`) is
//! read each time the page comes forward or the node's link opens while it
//! shows, and shown as named settings; it changes by editing its file.
//! Typing in the search shows every setting that matches, from every group.

use crate::connections::Connections;
use crate::kept::{self, APP, Owner};
use crate::nodes_table::NodesTable;
use crate::settings_table::SettingTable;
use crate::shortcuts;
use ahjo_app_kit::ask::{Answers, Ask};
use ahjo_app_kit::column::Column;
use ahjo_app_kit::connections::{self, Connected};
use ahjo_app_kit::frame::Status;
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::page::Meta;
use ahjo_app_kit::popup::{Opener, OpensPopup, Spot};
use ahjo_app_kit::settings::{DEFAULT_NODE, label};
use ahjo_app_kit::text::fuzzy;
use ahjo_app_kit::theme::{Theme, size, theme};
use ahjo_app_kit::widgets::field::{self, FieldEvent, TextField};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::pane;
use ahjo_app_kit::widgets::theme_picker::{self, Picker, ThemePicker};
use ahjo_app_kit::widgets::what_moved;
use ahjo_app_kit::zoom::Zoom;
use ahjo_app_kit::{Control, Host, Hub, Page, Setting};
use ahjo_core::{
    NodeId,
    commands::{ConfigShow, ConfigShown},
};
use gpui::MouseButton;
use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, Focusable, SharedString,
    Subscription, WeakEntity, Window, div, prelude::*, px,
};
use serde_json::Value;
use std::collections::HashMap;

/// The page's id, which no other page may take.
pub const ID: &str = "settings";

/// A group in the list: the shell's own, a page's, or the node's.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    App,
    Shortcuts,
    Page(&'static str),
    Node,
}

pub struct SettingsPage {
    hub: Entity<Hub>,
    host: Host,
    shown: bool,
    chosen: Group,
    search: Entity<TextField>,
    /// The connected node's config as it last answered, or why it did not.
    node_config: Option<Result<ConfigShown, String>>,
    /// What the connected node is connected to.
    connections: Entity<Connections>,
    /// The pages that declare settings, in the app's order.
    pages: Vec<Meta>,
    /// Every page's id and title.
    titles: Vec<(&'static str, &'static str)>,
    /// A field for each text setting.
    fields: HashMap<(Owner, &'static str), Entity<TextField>>,
    /// The settings that are tables, each with its rows' fields.
    tables: HashMap<(Owner, &'static str), Entity<SettingTable>>,
    /// The nodes the app shows.
    nodes: Entity<NodesTable>,
    /// What each field was last given: one that holds anything else is
    /// being typed in.
    given: HashMap<(Owner, &'static str), String>,
    _fields: Vec<Subscription>,
    /// The theme picker, while it is open.
    picker: Option<WeakEntity<ThemePicker>>,
    /// Where the theme's control was drawn, which the picker opens beside
    /// when a key asks for it.
    theme_at: Opener,
}

impl Page for SettingsPage {
    const ID: &'static str = ID;
    const TITLE: &'static str = "Settings";
    const F_KEY: Option<u8> = Some(9);
    const ANSWERS: &'static [Answers] = &[Answers::Reveal("setting")];

    /// The fields show what is kept now, and the node's config is read.
    fn shown(&mut self, shown: bool, _: &mut Window, cx: &mut Context<Self>) {
        self.shown = shown;
        if shown {
            crate::global_key::ask_again(cx);
        }
        if !shown {
            self.theme_at.cancel(cx);
        }
        if !shown && let Some(picker) = self.picker.take() {
            let _ = picker.update(cx, |p, cx| p.close(cx));
        }
        if shown {
            self.refresh(true, cx);
            self.read_node_config(cx);
            self.connections.update(cx, |c, cx| c.read(cx));
        }
    }

    fn link(
        &mut self,
        _: &NodeId,
        state: Option<LinkState>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // One gone from the settings may have been the first, whose this is.
        if matches!(state, Some(LinkState::Open) | None) {
            if self.shown {
                self.read_node_config(cx);
            }
            self.connections.update(cx, |c, cx| c.read(cx));
        }
    }

    /// Settings were read again from the file, or changed by a command: a
    /// field the user is typing in keeps what they typed.
    fn settings_changed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.refresh(false, cx);
        cx.notify();
    }

    /// Shows a setting by its key: its group, and for the theme, the
    /// picker open.
    fn answer(&mut self, ask: Ask, _: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Ask::Reveal { id, .. } = ask else {
            return;
        };
        self.search.update(cx, |f, cx| f.set("", false, cx));
        if APP.iter().any(|s| s.key == id) {
            self.chosen = Group::App;
        } else if let Some(m) = self
            .pages
            .iter()
            .find(|m| m.settings.iter().any(|s| s.key == id))
        {
            self.chosen = Group::Page(m.id);
        }
        if id == "theme" {
            // Beside the control, once it is drawn in the group just shown.
            let (page, host) = (cx.entity().downgrade(), self.host.clone());
            self.theme_at.when_drawn(
                cx,
                move |spot, window, cx| {
                    let _ = page.update(cx, |p, cx| p.picker_open(spot, window, cx));
                },
                move |cx| {
                    let words = "The theme picker did not open: Settings was not drawn.";
                    host.report(Status::failure(words), cx);
                },
            );
            cx.notify();
        } else if let Some(field) = self
            .fields
            .get(&(Owner::App, "node"))
            .filter(|_| id == "node")
        {
            // Asked for by someone the node does not answer: the caret
            // waits in its address.
            field::focus(field, window, cx);
        }
        cx.notify();
    }

    /// The search: typing finds a setting, and the arrows there step
    /// through the groups.
    fn focus(&self, cx: &App) -> Option<FocusHandle> {
        Some(self.search.focus_handle(cx))
    }
}

impl SettingsPage {
    pub fn new(
        hub: Entity<Hub>,
        host: Host,
        pages: Vec<Meta>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let titles = pages.iter().map(|p| (p.id, p.title)).collect();
        let pages: Vec<Meta> = pages
            .into_iter()
            .filter(|p| !p.settings.is_empty())
            .collect();
        let mut fields = HashMap::new();
        let mut tables = HashMap::new();
        let mut subscriptions = vec![];
        for (owner, setting) in kept::declared(&pages) {
            if let Control::Table { .. } = setting.control {
                let hub = hub.clone();
                let table = cx.new(|cx| SettingTable::new(hub, owner, setting, window, cx));
                tables.insert((owner, setting.key), table);
            }
            let Control::Text { default } = setting.control else {
                continue;
            };
            let field = cx.new(|cx| TextField::new(cx, default));
            let key = setting.key;
            subscriptions.push(cx.subscribe_in(
                &field,
                window,
                move |page: &mut Self, field, ev: &FieldEvent, _, cx| {
                    if let FieldEvent::Submit = ev {
                        let text = field.read(cx).text.trim().to_string();
                        page.write(owner, key, Value::from(text), cx);
                    }
                },
            ));
            fields.insert((owner, key), field);
        }
        let first = fields[&(Owner::App, "node")].clone();
        let nodes = cx.new(|cx| NodesTable::new(hub.clone(), first, cx));
        let search = cx.new(|cx| TextField::new(cx, "Search settings"));
        subscriptions.push(cx.subscribe(&search, |page, _, ev: &FieldEvent, cx| {
            match ev {
                FieldEvent::Changed => {}
                FieldEvent::Down => page.step(1),
                FieldEvent::Up => page.step(-1),
                _ => return,
            }
            cx.notify();
        }));
        let connections = cx.new(|cx| Connections::new(hub.clone(), host.clone(), cx));
        subscriptions.push(cx.observe(&connections, |_, _, cx| cx.notify()));
        // Another product may have been installed while the app was behind.
        subscriptions.push(cx.observe_window_activation(window, |page, window, cx| {
            if window.is_window_active() {
                page.connections.update(cx, |c, cx| c.read(cx));
            }
        }));
        Self {
            hub,
            host,
            connections,
            shown: false,
            chosen: Group::App,
            search,
            node_config: None,
            pages,
            titles,
            fields,
            tables,
            nodes,
            given: HashMap::new(),
            _fields: subscriptions,
            picker: None,
            theme_at: Opener::default(),
        }
    }

    /// The arrows in the search step through the groups.
    fn step(&mut self, by: isize) {
        let groups = self.groups();
        let at = groups.iter().position(|(g, _)| *g == self.chosen);
        let to = at.map_or(0, |i| i.saturating_add_signed(by).min(groups.len() - 1));
        self.chosen = groups[to].0;
    }

    /// Opens the picker at `spot`, beside the theme's control, the
    /// keyboard in it.
    fn picker_open(&mut self, spot: Spot, window: &mut Window, cx: &mut Context<Self>) {
        if self.picker.as_ref().is_some_and(|p| p.is_upgradable()) {
            return;
        }
        let Some(frame) = self.host.frame(cx) else {
            return;
        };
        let now = ahjo_app_kit::theme::theme(cx).direction;
        // It lines up with its control wherever on it the press was.
        let spot = spot.outlined().map_or(spot, Spot::thing);
        let page = cx.entity().downgrade();
        let picker = theme_picker::open(
            &frame,
            ID,
            spot,
            Picker::new(Some(now), false),
            move |d, _, cx| {
                let key = d.map_or("", |d| d.key());
                let _ = page.update(cx, |p, cx| {
                    p.write(Owner::App, "theme", Value::from(key), cx)
                });
            },
            window,
            cx,
        );
        self.picker = Some(picker.downgrade());
        cx.notify();
    }

    /// The theme's control: the theme drawn now, which opens the picker.
    fn theme_control(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let page = cx.entity().downgrade();
        theme_picker::button(t, "setting-app-theme")
            .child(self.theme_at.track())
            .on_popup(MouseButton::Left, move |spot, window, cx| {
                let _ = page.update(cx, |p, cx| p.picker_open(spot, window, cx));
            })
            .into_any_element()
    }

    /// The app's zoom: a step down, the size, a step up, and Reset while it
    /// is not 100%.
    fn size_control(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let now = self.hub.read(cx).settings.size;
        let zoom = |name: &'static str, words: &'static str, z: Zoom, cx: &mut Context<Self>| {
            kit::button(t, name, words, Kind::Plain)
                .debug_selector(move || name.into())
                .on_click(cx.listener(move |p, _, _, cx| {
                    p.hub.update(cx, |h, cx| h.zoom_app(z, 1, cx));
                    cx.notify();
                }))
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(zoom("setting-app-size-down", "−", Zoom::Out, cx))
            .child(
                div()
                    .min_w(px(size::CONTROL * 2.))
                    .flex()
                    .justify_center()
                    .text_color(t.text)
                    .debug_selector(move || format!("setting-app-size:{now}"))
                    .child(format!("{now}%")),
            )
            .child(zoom("setting-app-size-up", "+", Zoom::In, cx))
            .when(now != ahjo_app_kit::zoom::app::DEFAULT, |row| {
                row.child(zoom("setting-app-size-reset", "Reset", Zoom::Reset, cx))
            })
            .into_any_element()
    }

    /// Which Ahjo this app is, with What moved in each version; the
    /// build itself is the Update tooltip's and Report's.
    fn version_line(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let hub = self.hub.read(cx);
        let words = what_moved::row_words(&hub.versions, hub.build);
        let any = !hub.versions.is_empty();
        // The node this app talks to, which may run another build.
        let node = hub.fleet.here().hello.as_ref().map(|h| {
            let number = ahjo_core::versions::of(&hub.versions, &h.version).map(|v| v.number);
            format!(
                "The node {} runs {}.",
                label(&hub.settings.nodes, &h.node),
                ahjo_core::versions::build_name(number, &h.version)
            )
        });
        let page = cx.entity().downgrade();
        let row = div()
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .child(
                div()
                    .debug_selector(|| "setting-app-version".into())
                    .child(words),
            )
            .when(any, |d| {
                d.child(
                    kit::button(t, "what-moved-open", "What moved", Kind::Plain)
                        .debug_selector(|| "what-moved-open".into())
                        .on_popup(MouseButton::Left, move |spot, window, cx| {
                            let _ = page.update(cx, |p, cx| p.show_moved(spot, window, cx));
                        }),
                )
            });
        let value = div()
            .flex()
            .flex_col()
            .gap(px(size::HEAD_GAP))
            .child(row)
            .when_some(node, |d, node| {
                d.child(
                    div()
                        .debug_selector(|| "setting-node-version".into())
                        .text_color(t.dim)
                        .child(node),
                )
            });
        pane::line(t, "Version", value).into_any_element()
    }

    fn show_moved(&mut self, spot: Spot, window: &mut Window, cx: &mut Context<Self>) {
        let Some(frame) = self.host.frame(cx) else {
            return;
        };
        let versions = self.hub.read(cx).versions.clone();
        what_moved::open(&frame, ID, spot, versions, window, cx);
    }

    /// Asks the connected node for its config.
    fn read_node_config(&mut self, cx: &mut Context<Self>) {
        let asked = self
            .host
            .call(NodeId::default(), ConfigShow { section: None }, cx);
        cx.spawn(async move |this, cx| {
            let got = asked.await.map_err(|error| error.message);
            let _ = this.update(cx, |p, cx| {
                p.node_config = Some(got);
                cx.notify();
            });
        })
        .detach();
    }

    /// What the connected node is connected to, a switch for each; none
    /// until it has said.
    fn connection_part(
        &self,
        t: &Theme,
        within: bool,
        matches: &dyn Fn(&str) -> bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (node, listed) = self.connections.read(cx).listed(cx)?;
        let part = pane::section(
            t,
            if within {
                "Node · Connections"
            } else {
                "Connections"
            },
        );
        let rows = match listed {
            Ok(rows) => rows.clone(),
            // A search shows what matches, not what did not answer.
            Err(_) if within => return None,
            Err(e) => {
                let words = format!("The node's connections did not read: {}", e.message);
                return Some(part.child(pane::empty(t, words, None)).into_any_element());
            }
        };
        let mut lines = vec![];
        for (i, row) in rows.into_iter().enumerate() {
            let (connections, node) = (self.connections.clone(), node.clone());
            let id = format!("connection-{i}");
            let row = connections::shown(t, id, &row, move |change, _, cx| {
                connections.update(cx, |c, cx| {
                    c.switch_connection(node.as_str(), change.clone(), cx)
                });
            });
            if !matches("connections") && !matches(&row.name) {
                continue;
            }
            let selector = format!("connection-{i}-{}", row.state);
            let value = div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(size::RADIUS))
                .children(row.switch)
                .child(div().debug_selector(move || selector).child(kit::note(
                    t,
                    row.words,
                    Some(row.tone),
                )));
            lines.push(pane::line(t, row.name, value).items_start());
        }
        (!lines.is_empty()).then(|| part.children(lines).into_any_element())
    }

    /// The connected node's configuration, a part for each section it
    /// loaded, each key a named line; `matches` keeps the lines a search
    /// asks for. Then where it lives, and how it changes.
    fn node_parts(
        &self,
        t: &Theme,
        within: Option<&str>,
        matches: &dyn Fn(&str) -> bool,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        // The node's own section goes by the group's name alone.
        let named = |part: &str| match within {
            Some(group) if group != part => format!("{group} · {part}"),
            _ => part.to_string(),
        };
        // A search shows what matches, not that the node did not answer.
        if within.is_some() && !matches!(self.node_config, Some(Ok(_))) {
            return vec![];
        }
        let apart = self.hub.read(cx).fleet.here().state != LinkState::Open;
        let mut parts = vec![];
        let config = match &self.node_config {
            None => {
                return vec![
                    pane::empty(t, "Reading the node's configuration…", None).into_any_element(),
                ];
            }
            Some(Err(_)) if apart => {
                return vec![
                    pane::empty(
                        t,
                        "Not connected to the node. Its configuration shows here when it answers; \
                         the address this app dials is under App.",
                        None,
                    )
                    .into_any_element(),
                ];
            }
            Some(Err(why)) => {
                return vec![
                    pane::empty(
                        t,
                        format!("The node's configuration did not read: {why}"),
                        None,
                    )
                    .into_any_element(),
                ];
            }
            Some(Ok(config)) => config,
        };
        // The node's own section first, then the areas by name.
        let mut sections: Vec<_> = config.sections.iter().collect();
        sections.sort_by_key(|(name, _)| name.as_str() != "node");
        for (name, keys) in sections {
            let mut part = pane::section(t, named(&words(name, true)));
            let mut any = false;
            for (key, value) in keys {
                let label = config_label(name, key);
                if !matches(&label) && !matches(name) {
                    continue;
                }
                any = true;
                let items = plain(value);
                let lines = if items.len() >= COMPACT_FROM {
                    compact_list(t, name, key, &items)
                } else {
                    let mut lines = div().flex().flex_col();
                    for v in items {
                        // Each named for tests by where it is and what it says.
                        let selector = format!("node-config:{name}:{key}:{v}");
                        lines = lines.child(
                            div()
                                .debug_selector(move || selector)
                                .w_full()
                                .min_w_0()
                                .whitespace_normal()
                                .text_color(t.text)
                                .child(v),
                        );
                    }
                    lines
                };
                part = part.child(pane::line(t, label, lines).items_start());
            }
            if any {
                parts.push(part.into_any_element());
            }
        }
        let path = config.path.display().to_string();
        if matches("file") || matches(&path) {
            let selector = format!("node-config:path:{path}");
            let open = path.clone();
            parts.push(
                pane::section(t, named("File"))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(size::HEAD_GAP))
                            .child(
                                div()
                                    .debug_selector(move || selector)
                                    .flex_1()
                                    .min_w_0()
                                    .text_color(t.text)
                                    .child(path),
                            )
                            .child(
                                pane::act(t, "node-config-open", "Open")
                                    .tooltip(kit::tip("Edit it in Files"))
                                    .on_click(cx.listener(move |p, _, _, cx| {
                                        let ask = Ask::OpenPath {
                                            node: NodeId::default(),
                                            path: open.clone(),
                                            beside: false,
                                        };
                                        if let Err(e) = p.host.ask(ask, cx) {
                                            p.host.report(Status::failure(e.message), cx);
                                        }
                                    })),
                            ),
                    )
                    .child(kit::note(
                        t,
                        "A change applies when the node restarts; sessions stay.",
                        Some(t.dim),
                    ))
                    .into_any_element(),
            );
        }
        parts
    }

    /// Each field shows what is kept now; one being typed in only with
    /// `drafts`.
    fn refresh(&mut self, drafts: bool, cx: &mut Context<Self>) {
        for table in self.tables.values() {
            table.update(cx, |table, cx| table.refresh(drafts, cx));
        }
        self.nodes.update(cx, |nodes, cx| nodes.refresh(drafts, cx));
        let all: Vec<_> = self.fields.keys().copied().collect();
        for at in all {
            let given = self.given.get(&at).map_or("", String::as_str);
            if drafts || self.fields[&at].read(cx).text == given {
                self.fill(at, cx);
            }
        }
    }

    /// The field at `at` shows what is kept for it.
    fn fill(&mut self, at: (Owner, &'static str), cx: &mut Context<Self>) {
        let kept = self.value(at.0, at.1, cx);
        let text = kept.as_str().unwrap_or_default().to_string();
        // One that shows it already keeps its cursor and what can be undone.
        if self.fields[&at].read(cx).text != text {
            self.fields[&at].update(cx, |f, cx| f.set(&text, false, cx));
        }
        self.given.insert(at, text);
    }

    /// What is kept for `key` now, or its default.
    fn value(&self, owner: Owner, key: &str, cx: &App) -> Value {
        kept::value(self.hub.read(cx), owner, self.declared(owner, key))
    }

    fn declared(&self, owner: Owner, key: &str) -> &'static Setting {
        kept::declared(&self.pages)
            .find(|(whose, setting)| *whose == owner && setting.key == key)
            .expect("a declared setting")
            .1
    }

    /// Keeps a new value ([`kept::keep`]).
    fn write(&mut self, owner: Owner, key: &'static str, value: Value, cx: &mut Context<Self>) {
        let value = if owner == Owner::App && key == "node" {
            let listed = |node: &String| self.hub.read(cx).settings.others.contains(node);
            match node_address(value.as_str().unwrap_or_default()) {
                Ok(node) if listed(&node) => {
                    let why = format!("{node} is listed already.");
                    self.host.report(Status::failure(why), cx);
                    return;
                }
                Ok(node) => Value::from(node),
                // What is kept and dialled stays; what was typed stays to
                // be put right.
                Err(why) => {
                    self.host.report(Status::failure(why), cx);
                    return;
                }
            }
        } else {
            value
        };
        self.hub
            .update(cx, |h, cx| kept::keep(h, owner, key, value, cx));
        if self.fields.contains_key(&(owner, key)) {
            self.fill((owner, key), cx);
        }
        cx.notify();
    }

    fn control(
        &self,
        owner: Owner,
        setting: &Setting,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = setting.key;
        if owner == Owner::App && key == "theme" {
            return self.theme_control(t, cx);
        }
        if owner == Owner::App && key == "size" {
            return self.size_control(t, cx);
        }
        let id = format!("setting-{}-{key}", owner.name());
        let value = self.value(owner, key, cx);
        match setting.control {
            Control::Toggle { .. } => {
                let on = value.as_bool().unwrap_or(false);
                let selector = id.clone();
                kit::toggle(t, SharedString::from(id), on)
                    .debug_selector(move || selector)
                    .on_click(
                        cx.listener(move |p, _, _, cx| p.write(owner, key, Value::from(!on), cx)),
                    )
                    .into_any_element()
            }
            Control::Number { .. } => {
                let declared = *setting;
                let step = |steps: f64, text: &'static str, cx: &mut Context<Self>| {
                    let name = format!("{id}-{}", if steps < 0. { "down" } else { "up" });
                    let selector = name.clone();
                    let now = value.clone();
                    kit::button(t, SharedString::from(name), text, Kind::Plain)
                        .debug_selector(move || selector)
                        .on_click(cx.listener(move |p, _, _, cx| {
                            p.write(owner, key, declared.stepped(&now, steps), cx)
                        }))
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(step(-1., "−", cx))
                    .child(
                        div()
                            .min_w(px(size::CONTROL * 2.))
                            .flex()
                            .justify_center()
                            .text_color(t.text)
                            .child(match value.as_f64() {
                                Some(n) if n.fract() == 0. => format!("{n:.0}"),
                                _ => value.to_string(),
                            }),
                    )
                    .child(step(1., "+", cx))
                    .into_any_element()
            }
            Control::Choice { options, .. } => {
                let now = value.as_str().unwrap_or_default().to_string();
                let mut row = div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(size::HEAD_GAP));
                for &(option, words) in options {
                    let name = format!("{id}-{option}");
                    let selector = name.clone();
                    row = row.child(
                        kit::option(t, SharedString::from(name), words, option == now)
                            .debug_selector(move || selector)
                            .on_click(cx.listener(move |p, _, _, cx| {
                                p.write(owner, key, Value::from(option), cx)
                            })),
                    );
                }
                row.into_any_element()
            }
            Control::Table { .. } => self.tables[&(owner, key)].clone().into_any_element(),
            Control::Text { .. } => {
                let field = self.fields[&(owner, key)].clone();
                let selector = format!("{id}:{}", field.read(cx).text);
                div()
                    .debug_selector(move || selector)
                    .w_full()
                    .min_w_0()
                    .child(field)
                    .into_any_element()
            }
        }
    }

    /// The lines of `settings` that `matches` keeps.
    fn lines(
        &self,
        owner: Owner,
        settings: &[Setting],
        matches: &dyn Fn(&str) -> bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = vec![];
        for setting in settings {
            if !matches(setting.label) && !matches(setting.note) {
                continue;
            }
            let value = div()
                .flex()
                .flex_col()
                .items_start()
                .gap(px(size::RADIUS))
                .child(self.control(owner, setting, t, cx))
                .when(!setting.note.is_empty(), |d| {
                    d.child(kit::note(t, setting.note, Some(t.dim)))
                });
            // The first node stands in the list of them all.
            if owner == Owner::App && setting.key == "node" {
                out.push(
                    pane::section(t, "Nodes")
                        .child(kit::note(t, setting.note, Some(t.dim)))
                        .child(self.nodes.clone())
                        .into_any_element(),
                );
                continue;
            }
            // A table takes the width, under its own name.
            if let Control::Table { .. } = setting.control {
                out.push(
                    pane::section(t, setting.label)
                        .child(kit::note(t, setting.note, Some(t.dim)))
                        .child(self.control(owner, setting, t, cx))
                        .into_any_element(),
                );
                continue;
            }
            out.push(
                pane::line(t, setting.label, value)
                    .items_start()
                    .into_any_element(),
            );
        }
        out
    }

    /// The groups in the list's order, each with its name.
    fn groups(&self) -> Vec<(Group, String)> {
        let mut all = vec![
            (Group::App, "App".to_string()),
            (Group::Shortcuts, "Shortcuts".to_string()),
        ];
        all.extend(
            self.pages
                .iter()
                .map(|m| (Group::Page(m.id), m.title.to_string())),
        );
        all.push((Group::Node, "Node".to_string()));
        all
    }

    /// The parts of one group, or of every group a search matches.
    /// `within` when they stand under the group's own name, as a search
    /// shows them.
    fn parts(
        &self,
        group: Group,
        within: bool,
        matches: &dyn Fn(&str) -> bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        match group {
            Group::App => {
                let mut lines = self.lines(Owner::App, APP, matches, t, cx);
                if matches("version") || matches("what moved") {
                    lines.push(self.version_line(t, cx));
                }
                lines
            }
            Group::Shortcuts => shortcuts::parts(&self.host, &self.titles, matches, t, cx),
            Group::Page(id) => {
                let settings = self
                    .pages
                    .iter()
                    .find(|m| m.id == id)
                    .map(|m| m.settings)
                    .unwrap_or_default();
                self.lines(Owner::Page(id), settings, matches, t, cx)
            }
            Group::Node => {
                let mut parts: Vec<_> = self
                    .connection_part(t, within, matches, cx)
                    .into_iter()
                    .collect();
                parts.extend(self.node_parts(t, within.then_some("Node"), matches, cx));
                parts
            }
        }
    }
}

/// A node's address as typed, made whole: nothing typed is this
/// computer's own node, and `host:port` gets its `http://`. What could
/// not be an address is refused in words instead of dialled for ever.
pub(crate) fn node_address(typed: &str) -> Result<String, String> {
    let typed = typed.trim().trim_end_matches('/');
    if typed.is_empty() {
        return Ok(DEFAULT_NODE.into());
    }
    let (scheme, host) = match typed.strip_prefix("https://") {
        Some(host) => ("https://", host),
        None => ("http://", typed.strip_prefix("http://").unwrap_or(typed)),
    };
    let plain = !host.is_empty()
        && !host.contains("://")
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-:[]_".contains(c));
    if !plain {
        return Err(format!(
            "“{typed}” is not a node's address: write it as http://host:port."
        ));
    }
    Ok(format!("{scheme}{host}"))
}

/// What a node's config key is called here: the few every node has by
/// their meaning, any other as its words.
fn config_label(section: &str, key: &str) -> String {
    match (section, key) {
        ("node", "listen") => "Address".into(),
        ("terminals", "socket") => "tmux socket".into(),
        ("files", "roots") => "Folders".into(),
        (_, "enabled") => "On".into(),
        _ => words(key, true),
    }
}

/// A config key or section as words: `copy_on_select` reads "Copy on
/// select"; `first` capitalises it.
fn words(key: &str, first: bool) -> String {
    let spaced = key.replace(['_', '-'], " ");
    let mut c = spaced.chars();
    match c.next() {
        Some(f) if first => f.to_uppercase().chain(c).collect(),
        _ => spaced,
    }
}

/// A config value as plain lines: a string as written, a list one item a
/// line, on and off for a switch.
/// A list this long reads as a compact one: its kinds said once, its
/// folders shown from where they share.
const COMPACT_FROM: usize = 5;

/// A long list's items in groups: the leading word they share (`beads`),
/// the folder they all sit in, if any, and each item as it reads there.
#[derive(Debug, PartialEq)]
struct Bunch {
    kind: String,
    folder: Option<String>,
    /// Each item whole, and as it reads under its kind and folder.
    items: Vec<(String, String)>,
}

fn bunches(items: &[String]) -> Vec<Bunch> {
    let mut out: Vec<(String, Vec<(String, String)>)> = vec![];
    for item in items {
        let (kind, rest) = item.split_once(' ').unwrap_or(("", item));
        let rest = (item.clone(), rest.trim().to_string());
        match out.iter_mut().find(|(k, _)| k == kind) {
            Some((_, list)) => list.push(rest),
            None => out.push((kind.to_string(), vec![rest])),
        }
    }
    out.into_iter()
        .map(|(kind, items)| {
            let folder = common_folder(items.iter().map(|(_, r)| r.as_str()));
            let items = match &folder {
                Some(f) => items
                    .into_iter()
                    .map(|(whole, rest)| {
                        let under = rest
                            .strip_prefix(f.as_str())
                            .and_then(|r| r.strip_prefix('/'))
                            .filter(|r| !r.is_empty())
                            .map_or(rest.clone(), str::to_string);
                        (whole, under)
                    })
                    .collect(),
                None => items,
            };
            Bunch {
                kind,
                folder,
                items,
            }
        })
        .collect()
}

/// The deepest folder every path sits in or is, when there are several
/// paths and it is not the root.
fn common_folder<'a>(paths: impl Iterator<Item = &'a str>) -> Option<String> {
    let paths: Vec<&str> = paths.collect();
    if paths.len() < 2 || !paths.iter().all(|p| p.starts_with('/')) {
        return None;
    }
    let parts = |p: &'a str| p.split('/').filter(|s| !s.is_empty()).collect::<Vec<_>>();
    let mut common = parts(paths[0]);
    for p in &paths[1..] {
        let other = parts(p);
        let same = common
            .iter()
            .zip(&other)
            .take_while(|(a, b)| a == b)
            .count();
        common.truncate(same);
    }
    // A path that is the folder itself stays whole; the folder is the one
    // the others sit under.
    if paths.iter().all(|p| parts(p).len() == common.len()) {
        common.pop();
    }
    (!common.is_empty()).then(|| format!("/{}", common.join("/")))
}

/// A long list as its kinds, each with its folder and then its items in a
/// wrapping flow; a folder that is itself listed is said in the head. Each
/// item is named for tests by its whole value.
fn compact_list(t: &Theme, name: &str, key: &str, items: &[String]) -> Div {
    let mut out = div().flex().flex_col().gap(px(size::LABEL_BOTTOM));
    for b in bunches(items) {
        let itself = b.folder.as_ref().and_then(|f| {
            b.items
                .iter()
                .find(|(_, shown)| shown == f)
                .map(|(whole, _)| whole.clone())
        });
        let others: Vec<_> = b
            .items
            .iter()
            .filter(|(whole, _)| Some(whole) != itself.as_ref())
            .collect();
        let count = others.len();
        let mut words = vec![];
        if !b.kind.is_empty() {
            words.push(b.kind.clone());
        }
        words.push(match (&b.folder, &itself) {
            (Some(f), Some(_)) => format!("{f} and {count} in it"),
            (Some(f), None) => format!("{count} in {f}"),
            (None, _) => format!("{count}"),
        });
        let mut head = div().text_color(t.dim).child(words.join(" · "));
        if let Some(whole) = itself {
            let selector = format!("node-config:{name}:{key}:{whole}");
            head = head.debug_selector(move || selector);
        }
        let mut flow = div()
            .flex()
            .flex_wrap()
            .gap_x(px(size::HEAD_GAP * 2.))
            .text_color(t.text);
        for (whole, shown) in others {
            let selector = format!("node-config:{name}:{key}:{whole}");
            flow = flow.child(div().debug_selector(move || selector).child(shown.clone()));
        }
        out = out.child(div().flex().flex_col().child(head).child(flow));
    }
    out
}

fn plain(value: &Value) -> Vec<String> {
    match value {
        Value::String(s) => vec![s.clone()],
        Value::Bool(true) => vec!["on".into()],
        Value::Bool(false) => vec!["off".into()],
        Value::Array(items) if items.is_empty() => vec!["none".into()],
        Value::Array(items) => items.iter().flat_map(plain).collect(),
        Value::Object(map) => map
            .iter()
            .map(|(k, v)| format!("{}: {}", words(k, false), plain(v).join(", ")))
            .collect(),
        other => vec![other.to_string()],
    }
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let query = self.search.read(cx).text.trim().to_lowercase();
        let groups = self.groups();
        let mut rows = div().flex().flex_col();
        for (group, name) in &groups {
            let group = *group;
            let chosen = query.is_empty() && self.chosen == group;
            let id = match group {
                Group::App => "app".to_string(),
                Group::Shortcuts => "shortcuts".to_string(),
                Group::Page(p) => p.to_string(),
                Group::Node => "node".to_string(),
            };
            let selector = format!("settings-group-{id}");
            rows = rows.child(
                pane::row(&t, SharedString::from(selector.clone()), chosen)
                    .debug_selector(move || selector)
                    .child(pane::cell(name.clone()))
                    .on_click(cx.listener(move |p, _, window, cx| {
                        p.chosen = group;
                        p.search.update(cx, |f, cx| f.set("", false, cx));
                        let _ = window;
                        cx.notify();
                    })),
            );
        }
        let list = pane::list(
            &t,
            "settings-groups",
            pane::list_head(&t, Some(self.search.clone().into_any_element())),
            rows,
        );
        let hub = self.hub.read(cx);
        let taken = hub.side_room() + hub.panel_room(ID).unwrap_or(0.);
        let room = f32::from(window.viewport_size().width) - taken;
        let list = Column::list("settings", size::LIST).sized(list, room, &self.hub, window, cx);
        // A slipped letter is forgiven; the settings keep their order.
        let matches = |words: &str| fuzzy::matches(&query, &[words]).is_some();
        let (title, body) = if query.is_empty() {
            let name = groups
                .iter()
                .find(|(g, _)| *g == self.chosen)
                .map(|(_, n)| n.clone())
                .unwrap_or_default();
            let title = match self.chosen {
                Group::Node => match &self.hub.read(cx).fleet.here().hello {
                    Some(h) => {
                        format!("Node {}", label(&self.hub.read(cx).settings.nodes, &h.node))
                    }
                    None => name,
                },
                _ => name,
            };
            (title, self.parts(self.chosen, false, &matches, &t, cx))
        } else {
            let mut all = vec![];
            for (group, name) in &groups {
                let parts = self.parts(*group, true, &matches, &t, cx);
                if parts.is_empty() {
                    continue;
                }
                // The node's parts carry their group's name themselves.
                if *group == Group::Node {
                    all.extend(parts);
                } else {
                    all.push(
                        pane::section(&t, name.clone())
                            .children(parts)
                            .into_any_element(),
                    );
                }
            }
            if all.is_empty() {
                all.push(pane::empty(&t, "No setting matches.", None).into_any_element());
            }
            (format!("Settings matching “{query}”"), all)
        };
        let on_head = match query.is_empty() && self.chosen == Group::Shortcuts {
            true => shortcuts::head(&t, cx),
            false => vec![],
        };
        // The node's own configuration is paths: they use the width.
        let detail = if query.is_empty() && self.chosen == Group::Node {
            pane::detail_wide
        } else {
            pane::detail
        };
        pane::page(
            &t,
            list,
            detail(
                &t,
                "settings-page",
                pane::head(&t)
                    .child(pane::title(&t, title))
                    .children(on_head),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(size::HEAD_GAP))
                    .children(body),
            ),
        )
    }
}

#[cfg(test)]
mod compact_tests {
    use super::*;

    #[test]
    fn a_typed_node_address_is_made_whole_or_refused() {
        assert_eq!(node_address("  ").as_deref(), Ok(DEFAULT_NODE));
        assert_eq!(node_address("rig:7310/").as_deref(), Ok("http://rig:7310"));
        assert_eq!(
            node_address("http://127.0.0.1:7310").as_deref(),
            Ok("http://127.0.0.1:7310")
        );
        assert_eq!(
            node_address("https://rig.tail.ts.net").as_deref(),
            Ok("https://rig.tail.ts.net")
        );
        assert!(node_address("not a url").is_err());
        assert!(node_address("ftp://rig").is_err());
    }

    #[test]
    fn a_long_list_says_its_kind_once_and_its_folders_from_where_they_share() {
        let items: Vec<String> = [
            "beads /work",
            "beads /work/alpha",
            "beads /work/games/bravo",
            "github owner/repo",
            "beads /work/charlie",
        ]
        .map(String::from)
        .into();
        let b = bunches(&items);
        assert_eq!(
            (b[0].kind.as_str(), b[0].folder.as_deref()),
            ("beads", Some("/work"))
        );
        let shown: Vec<&str> = b[0].items.iter().map(|(_, s)| s.as_str()).collect();
        assert_eq!(shown, ["/work", "alpha", "games/bravo", "charlie"]);
        assert_eq!(b[0].items[1].0, "beads /work/alpha");
        assert_eq!(
            (b[1].kind.as_str(), b[1].folder.as_deref()),
            ("github", None)
        );
        assert_eq!(b[1].items[0].1, "owner/repo");
        // Siblings sit in their parent; nothing shared is no folder.
        assert_eq!(
            common_folder(["/a/b", "/a/c"].into_iter()).as_deref(),
            Some("/a")
        );
        assert_eq!(common_folder(["/a", "/b"].into_iter()), None);
    }
}
