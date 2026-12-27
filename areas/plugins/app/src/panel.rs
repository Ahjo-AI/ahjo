//! A plugin's page in a tab of the window's panel: in the kit's web view, loaded
//! from the plugin's own address, on Windows; in the browser on Linux,
//! which has none (ADR 0006). Whether its program answers is checked each
//! time it opens, and said with the address when it does not.

use crate::fact::{self, Fact, READY, READY_SCRIPT};
use crate::{icon, look};
use ahjo_app_kit::Host;
use ahjo_app_kit::frame::Status;
use ahjo_app_kit::panel::{Kept, PanelView};
use ahjo_app_kit::theme::{Theme, theme};
use ahjo_app_kit::web_view::{self, WebSurface, WebViewSetup};
use ahjo_app_kit::widgets::{kit, pane};
use ahjo_core::NodeId;
use ahjo_plugins_contract::{Plugin, PluginList};
use ahjo_terminals_contract::SessionList;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, IntoElement, ParentElement, Render,
    RenderImage, SharedString, Styled, Subscription, Window, div, prelude::*, px,
};
use std::collections::HashMap;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::Duration;

/// The name of plugin `name`'s content in the window's panel.
pub(crate) fn content(name: &str) -> String {
    format!("{CONTENT}{name}")
}
pub(crate) const CONTENT: &str = "plugin-";

/// How long its program has to take the connection.
const REACH: Duration = Duration::from_secs(2);

/// How many icons wait to be read, at most. They wait apart from the rest,
/// so a page that sends them without end delays no page's facts.
const ICONS: usize = 8;

/// Whether the shown plugin's program answers at its address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    Checking,
    Answers,
    /// It answers, and its page goes to the browser, where the user has not
    /// opened it since the app started.
    Unopened,
    Silent,
}

/// What a plugin's page says to the panel.
enum Said {
    /// Its document is read: it can be told the facts.
    Ready,
    /// Its icon, as [`icon::read`] takes it.
    Icon(String),
}

impl Said {
    fn of(message: &str) -> Option<Self> {
        if message == READY {
            return Some(Said::Ready);
        }
        // A longer one is no icon, and is not kept to find that out.
        let icon = message.strip_prefix(icon::MESSAGE)?;
        (icon.len() <= icon::MOST).then(|| Said::Icon(icon.into()))
    }
}

/// Who asks for a plugin.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum By {
    /// The panel opens, and the keyboard goes there.
    User,
    /// An agent's `ahjo plugin open`: a hidden panel stays hidden.
    Command,
}

/// A plugin asked for: by name, or the last shown or the first.
struct Wanted {
    name: Option<String>,
    by: By,
}

/// Every plugin's page, each drawn in a [`Tab`] of its own.
pub struct Panel {
    host: Host,
    /// What the serving node's config names; `None` until it answered.
    plugins: Option<Result<Vec<Plugin>, String>>,
    /// Each plugin opened: whether it answers, and its tab.
    opened: HashMap<String, (Reach, Entity<Tab>)>,
    /// The plugin shown last, by name.
    last: Option<String>,
    /// The plugins to show once the plugins are read, in order.
    pending: Vec<Wanted>,
    /// The plugins whose tabs came back after a restart, to be reached once
    /// the plugins are read.
    reopened: Vec<String>,
    /// The plugin whose tab takes the keyboard when it is next drawn.
    takes_keys: Option<String>,
    /// Each plugin's web view, kept while the app runs so switching back
    /// finds its page as it was.
    surfaces: HashMap<String, WebSurface>,
    /// Each plugin's icon, once its page brought one.
    icons: HashMap<String, Arc<RenderImage>>,
    /// The session every page was last told. The theme needs no such
    /// memory: it is told whenever it is set.
    told: Option<Fact>,
    /// What was run in which plugin's page, in order.
    #[cfg(test)]
    ran: Vec<(String, String)>,
    sessions: Option<Entity<SessionList>>,
    /// The number of the latest reach check, and which each plugin waits
    /// for.
    checks: HashMap<String, u64>,
    check: u64,
    /// A plugin whose page is ready to be told, by name.
    heard: async_channel::Sender<String>,
    /// The icon a plugin's page brought, by the plugin's name.
    icons_heard: async_channel::Sender<(String, String)>,
}

impl Panel {
    pub fn new(host: Host, _: &mut Window, cx: &mut Context<Self>) -> Self {
        let sessions = host.model::<SessionList>(cx);
        if let Some(sessions) = &sessions {
            cx.observe(sessions, |panel, _, cx| panel.tell_all(cx))
                .detach();
        }
        cx.observe_global::<Theme>(|panel, cx| panel.tell_theme(cx))
            .detach();
        let (heard, hearing) = async_channel::unbounded::<String>();
        cx.spawn(async move |this, cx| {
            while let Ok(name) = hearing.recv().await {
                if this.update(cx, |panel, cx| panel.tell(&name, cx)).is_err() {
                    return;
                }
            }
        })
        .detach();
        let (icons, bringing) = async_channel::bounded::<(String, String)>(ICONS);
        cx.spawn(async move |this, cx| {
            while let Ok((name, said)) = bringing.recv().await {
                let svg = cx.update(|cx| cx.svg_renderer());
                let icon = cx
                    .background_spawn(async move { icon::read(&said, svg) })
                    .await;
                if this
                    .update(cx, |panel, cx| panel.keep_icon(name, icon, cx))
                    .is_err()
                {
                    return;
                }
            }
        })
        .detach();
        Self {
            host,
            plugins: None,
            opened: HashMap::new(),
            last: None,
            pending: Vec::new(),
            reopened: Vec::new(),
            takes_keys: None,
            surfaces: HashMap::new(),
            icons: HashMap::new(),
            told: None,
            #[cfg(test)]
            ran: vec![],
            sessions,
            checks: HashMap::new(),
            check: 0,
            heard,
            icons_heard: icons,
        }
    }

    fn fact(&self, cx: &App) -> Option<Fact> {
        fact::fact(self.sessions.as_ref()?.read(cx))
    }

    /// Runs `script` in plugin `name`'s page, when it has one.
    fn run(&mut self, name: &str, script: &str) {
        let Some(surface) = self.surfaces.get(name) else {
            return;
        };
        surface.run(script);
        #[cfg(test)]
        self.ran.push((name.into(), script.into()));
    }

    fn run_in_all(&mut self, script: &str) {
        let mut names: Vec<String> = self.surfaces.keys().cloned().collect();
        names.sort();
        for name in names {
            self.run(&name, script);
        }
    }

    /// The session in focus changed: every page hears it.
    fn tell_all(&mut self, cx: &mut Context<Self>) {
        let fact = self.fact(cx);
        if fact == self.told {
            return;
        }
        self.told = fact;
        self.run_in_all(&fact::told(self.told.as_ref()));
    }

    /// The app is drawn in another theme: every page hears it.
    fn tell_theme(&mut self, cx: &mut Context<Self>) {
        self.run_in_all(&look::told(theme(cx)));
    }

    /// Plugin `name`'s page loaded: it hears both facts, the theme first,
    /// so what it draws on hearing the session is drawn in it.
    fn tell(&mut self, name: &str, cx: &mut Context<Self>) {
        self.run(name, &look::told(theme(cx)));
        self.run(name, &fact::told(self.told.as_ref()));
    }

    /// Plugin `name`'s page brought `icon`; with none, or one that does not
    /// read, its name stands alone in the head.
    fn keep_icon(&mut self, name: String, icon: Option<Arc<RenderImage>>, cx: &mut Context<Self>) {
        let old = match icon {
            Some(icon) => self.icons.insert(name, icon),
            None => self.icons.remove(&name),
        };
        if let Some(old) = old {
            cx.drop_image(old, None);
        }
        cx.notify();
    }

    /// Reads the plugins the serving node's config names, then shows one
    /// if one was asked for meanwhile.
    pub fn read_plugins(&mut self, cx: &mut Context<Self>) {
        let task = self
            .host
            .call::<PluginList>(NodeId(String::new()), PluginList {}, cx);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |panel, cx| {
                panel.plugins = Some(result.map(|l| l.plugins).map_err(|e| e.message));
                panel.reach_reopened(cx);
                for wanted in std::mem::take(&mut panel.pending) {
                    panel.show(wanted, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Plugin `name`'s tab, there before a restart, shows its page again.
    pub fn reopen(&mut self, name: &str, cx: &mut Context<Self>) {
        self.show_tab(name, Reach::Checking, cx);
        self.reopened.push(name.to_owned());
        self.read_plugins(cx);
    }

    /// Those not read yet, the node not answering, wait for the next read.
    fn reach_reopened(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(plugins)) = &self.plugins else {
            return;
        };
        let names = std::mem::take(&mut self.reopened);
        let found = plugins.iter().filter(|p| names.contains(&p.name));
        for plugin in found.cloned().collect::<Vec<_>>() {
            self.reach(plugin, false, cx);
        }
    }

    /// The plugins' names, once they are read.
    pub(crate) fn names(&self) -> impl Iterator<Item = &str> {
        let read = self.plugins.iter().flatten().flatten();
        read.map(|p| p.name.as_str())
    }

    /// Ctrl+Shift+U: the panel shows the last plugin shown, or the first; or,
    /// with the keyboard in one, it hides.
    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let in_one = |name: &String| (self.host).panel_has_keys(&content(name), window, cx);
        if self.opened.keys().any(in_one) {
            self.host.put_panel_away(cx);
            return;
        }
        self.open(None, By::User, cx);
    }

    /// Shows plugin `name` (or the last shown, or the first) in the panel,
    /// reading the plugins afresh first. The keyboard goes there with the
    /// user; for a command a hidden panel stays hidden, and the plugin waits
    /// in it.
    pub(crate) fn open(&mut self, name: Option<String>, by: By, cx: &mut Context<Self>) {
        self.pending.push(Wanted { name, by });
        self.read_plugins(cx);
    }

    fn show(&mut self, wanted: Wanted, cx: &mut Context<Self>) {
        let plugins = match &self.plugins {
            Some(Ok(plugins)) => plugins,
            Some(Err(why)) => {
                let why = format!("The plugins did not read: {why}");
                self.host.report(Status::failure(why), cx);
                return;
            }
            None => return,
        };
        // A name asked for is found as plugin open finds it, and one not
        // there is said; else the one shown last, or the first by name.
        let plugin = match wanted.name {
            Some(name) => match ahjo_plugins_contract::find(plugins, &name) {
                Ok(found) => Some(found.clone()),
                Err(e) => {
                    self.host.report(Status::failure(e.message), cx);
                    return;
                }
            },
            None => self
                .last
                .as_ref()
                .and_then(|last| plugins.iter().find(|p| &p.name == last))
                .or_else(|| plugins.first())
                .cloned(),
        };
        let Some(plugin) = plugin else {
            self.host.report(
                Status::failure(
                    "No plugin: name one in [plugins] in the node's config.toml (ADR 0007).",
                ),
                cx,
            );
            return;
        };
        self.tell_all(cx);
        if wanted.by == By::User {
            self.takes_keys = Some(plugin.name.clone());
        }
        // One whose program answered shows as it was left while it is
        // checked again.
        let reach = match self.opened.get(&plugin.name) {
            Some((Reach::Answers, _)) => Reach::Answers,
            _ => Reach::Checking,
        };
        let tab = self.tab(&plugin.name, reach, cx);
        let shows = match wanted.by {
            By::User => {
                self.host.show_panel(tab, cx);
                true
            }
            By::Command => self.host.offer_panel(tab, cx),
        };
        // One that waits opens no browser either.
        self.reach(plugin, shows, cx);
    }

    /// Plugin `name`'s tab comes forward, opened when it has none.
    fn show_tab(&mut self, name: &str, reach: Reach, cx: &mut Context<Self>) {
        let tab = self.tab(name, reach, cx);
        self.host.show_panel(tab, cx);
    }

    /// Plugin `name`'s tab, made when it has none.
    fn tab(
        &mut self,
        name: &str,
        reach: Reach,
        cx: &mut Context<Self>,
    ) -> ahjo_app_kit::panel::Panel {
        let me = cx.entity();
        let tab = match self.opened.get(name) {
            Some((_, tab)) => tab.clone(),
            None => cx.new(|cx| Tab::new(&me, name, cx)),
        };
        self.opened.insert(name.to_owned(), (reach, tab.clone()));
        cx.notify();
        ahjo_app_kit::panel::Panel::new(&content(name), tab)
    }

    /// Checks that the plugin's program answers at its address, off the
    /// app's thread; then shows its page, or says it does not answer. Where
    /// pages show in the browser it opens there only if the user `asked`.
    fn reach(&mut self, plugin: Plugin, asked: bool, cx: &mut Context<Self>) {
        self.check += 1;
        let check = self.check;
        self.checks.insert(plugin.name.clone(), check);
        let page = plugin.page.clone();
        let answering = cx.background_spawn(async move { answers(&page) });
        cx.spawn(async move |this, cx| {
            let answers = answering.await;
            let _ = this.update(cx, |panel, cx| {
                if panel.checks.get(&plugin.name) != Some(&check) {
                    return;
                }
                let mut was_open = false;
                if let Some((reach, _)) = panel.opened.get_mut(&plugin.name) {
                    was_open = *reach == Reach::Answers;
                    *reach = match answers {
                        true if asked || was_open || web_view::SHOWS_INSIDE => Reach::Answers,
                        true => Reach::Unopened,
                        false => Reach::Silent,
                    };
                }
                // The browser has the page of one that answered before.
                if asked && answers && !was_open && !web_view::SHOWS_INSIDE {
                    cx.open_url(&plugin.page);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn plugin(&self, name: &str) -> Option<(&Plugin, Reach)> {
        let (reach, _) = self.opened.get(name)?;
        let plugins = self.plugins.as_ref()?.as_ref().ok()?;
        Some((plugins.iter().find(|p| p.name == name)?, *reach))
    }

    /// What plugin `name`'s tab shows; `focus` stands for its page's
    /// keyboard.
    fn body(
        &mut self,
        name: &str,
        focus: &FocusHandle,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some((plugin, reach)) = self.plugin(name) else {
            let why = match &self.plugins {
                Some(Err(why)) => format!("The plugins did not read: {why}"),
                Some(Ok(_)) => format!("{name} is no longer in the node's config.toml."),
                None => "Reading the plugins…".into(),
            };
            return pane::empty(t, why, None).into_any_element();
        };
        let plugin = plugin.clone();
        match reach {
            Reach::Checking => pane::empty(
                t,
                format!("Reaching {} at {}…", plugin.name, plugin.page),
                None,
            )
            .into_any_element(),
            Reach::Silent => pane::empty(
                t,
                format!("{} does not answer at {}.", plugin.name, plugin.page),
                Some(
                    kit::button(t, "plugin-retry", "Try again", kit::Kind::Plain)
                        .on_click(cx.listener(move |panel, _, _, cx| {
                            panel.show_tab(&plugin.name, Reach::Checking, cx);
                            panel.reach(plugin.clone(), true, cx);
                        }))
                        .into_any_element(),
                ),
            )
            .into_any_element(),
            Reach::Unopened => pane::empty(
                t,
                format!("{} opens in the browser: {}", plugin.name, plugin.page),
                Some(
                    kit::button(t, "plugin-open", "Open", kit::Kind::Plain)
                        .debug_selector(|| "plugin-open".into())
                        .on_click(cx.listener(move |panel, _, _, cx| {
                            panel.reach(plugin.clone(), true, cx);
                        }))
                        .into_any_element(),
                ),
            )
            .into_any_element(),
            Reach::Answers if !web_view::SHOWS_INSIDE => pane::empty(
                t,
                format!("{} opened in the browser: {}", plugin.name, plugin.page),
                Some(
                    kit::button(t, "plugin-browser", "Open again", kit::Kind::Plain)
                        .on_click(move |_, _, cx| cx.open_url(&plugin.page))
                        .into_any_element(),
                ),
            )
            .into_any_element(),
            Reach::Answers => self.page(&plugin, focus, t, cx),
        }
    }

    /// The plugin's page in the web view, or why the view did not open.
    fn page(&mut self, plugin: &Plugin, focus: &FocusHandle, t: &Theme, cx: &App) -> AnyElement {
        let surface = self.surfaces.entry(plugin.name.clone()).or_default();
        let key = ahjo_app_kit::keys_file::first("plugins.panel", cx);
        surface.panel_key(key.filter(|_| self.host.shortcuts_on(cx)));
        if let Some(failed) = surface.failed() {
            return pane::empty(
                t,
                format!("The page could not open: {}", failed.message),
                None,
            )
            .into_any_element();
        }
        let heard = self.heard.clone();
        let icons = self.icons_heard.clone();
        let name = plugin.name.clone();
        let focus = focus.clone();
        div()
            .size_full()
            .debug_selector(|| "plugin-page".into())
            .child(surface.element(plugin.page.clone(), move || {
                WebViewSetup {
                    data_dir: std::env::var_os("LOCALAPPDATA")
                        .map(|d| std::path::PathBuf::from(d).join("Ahjo").join("plugins-web")),
                    script: Some(format!("{READY_SCRIPT}\n{}", icon::SCRIPT)),
                    on_message: Some(Box::new(move |message| match Said::of(&message) {
                        Some(Said::Ready) => {
                            let _ = heard.try_send(name.clone());
                        }
                        Some(Said::Icon(icon)) => {
                            let _ = icons.try_send((name.clone(), icon));
                        }
                        None => {}
                    })),
                    focus: Some(focus),
                    ..WebViewSetup::default()
                }
            }))
            .into_any_element()
    }
}

/// A plugin's name as the head draws it: a name's first letter is a
/// capital there, as every other head's is.
pub(crate) fn heading(name: &str) -> String {
    let mut letters = name.chars();
    letters
        .next()
        .map(|first| first.to_uppercase().chain(letters).collect())
        .unwrap_or_default()
}

/// Whether something takes a connection at `page`'s host and port.
fn answers(page: &str) -> bool {
    let Some((secure, host)) = ahjo_plugins_contract::host(page) else {
        return false;
    };
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let with_port = if host
        .rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok())
    {
        host.to_string()
    } else {
        format!("{host}:{}", if secure { 443 } else { 80 })
    };
    let Ok(addresses) = with_port.to_socket_addrs() else {
        return false;
    };
    addresses
        .into_iter()
        .any(|a| TcpStream::connect_timeout(&a, REACH).is_ok())
}

/// One plugin's page, in its own tab.
struct Tab {
    panel: Entity<Panel>,
    /// The plugin, by name.
    name: String,
    /// Stands for the page's keyboard: an Escape it leaves comes here.
    focus: FocusHandle,
    _changed: Subscription,
}

impl Tab {
    fn new(panel: &Entity<Panel>, name: &str, cx: &mut Context<Self>) -> Self {
        Self {
            panel: panel.clone(),
            name: name.to_owned(),
            focus: cx.focus_handle(),
            _changed: cx.observe(panel, |_, _, cx| cx.notify()),
        }
    }
}

impl PanelView for Tab {
    fn label(&self, _: &App) -> SharedString {
        heading(&self.name).into()
    }

    fn kept(&self, _: &App) -> Option<Kept> {
        Some(Kept::new(content(&self.name)))
    }

    fn head(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let icon = self.panel.read(cx).icons.get(&self.name).cloned();
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .min_w_0()
            .flex_1()
            .children(icon.map(|icon| icon::drawn(&self.name, icon)))
            .child(pane::title(theme(cx), heading(&self.name)))
            .into_any_element()
    }

    /// Closed, its page ends; opened again, it starts afresh.
    fn closed(&mut self, cx: &mut Context<Self>) {
        self.panel.update(cx, |panel, _| {
            panel.opened.remove(&self.name);
            panel.checks.remove(&self.name);
            panel.surfaces.remove(&self.name);
        });
    }

    fn focus(&self, _: &App) -> Option<FocusHandle> {
        Some(self.focus.clone())
    }
}

impl Render for Tab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let (name, focus) = (self.name.clone(), self.focus.clone());
        let (body, takes_keys) = self.panel.update(cx, |panel, cx| {
            // The one drawn is the one the key brings back.
            panel.last = Some(name.clone());
            let takes_keys = panel.takes_keys.take_if(|n| *n == name).is_some();
            (panel.body(&name, &focus, &t, cx), takes_keys)
        });
        if takes_keys {
            window.focus(&focus, cx);
        }
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_app_kit::theme::Direction;
    use gpui::TestAppContext;

    /// A page for the shell to show.
    struct Toy;
    impl ahjo_app_kit::Page for Toy {
        const ID: &'static str = "sessions";
        const TITLE: &'static str = "Terminals";
    }
    impl Render for Toy {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
        }
    }
    fn toy(host: Host, window: &mut Window, cx: &mut App) -> ahjo_app_kit::Mounted {
        ahjo_app_kit::mount(host, window, cx, |_, _, _| Toy)
    }

    /// Linux has no web view, so the pages here are surfaces never opened
    /// and the test reads what the panel ran in each. That a web view's
    /// page takes it is seen in the Windows app.
    #[gpui::test]
    fn a_page_is_told_the_theme_when_it_loads_and_when_the_theme_changes(cx: &mut TestAppContext) {
        cx.update(ahjo_app_shell::prepare);
        let (shell, cx) =
            cx.add_window_view(|window, cx| ahjo_app_shell::start(&[toy], None, None, window, cx));
        let hub = shell.read_with(cx, |s, _| s.hub().clone());
        let host = Host::new(&hub).for_page("plugins", &[]);
        let panel = cx.update(|window, cx| cx.new(|cx| Panel::new(host, window, cx)));
        panel.update(cx, |panel, _| {
            for name in ["alpha", "beta"] {
                panel.surfaces.insert(name.into(), WebSurface::default());
            }
        });
        let night = look::told(&Theme::new(Direction::Night));
        let saga = look::told(&Theme::new(Direction::Saga));
        let no_session = fact::told(None);
        assert_ne!(night, saga);
        let ran = |cx: &mut gpui::VisualTestContext| {
            cx.run_until_parked();
            panel.update(cx, |panel, _| std::mem::take(&mut panel.ran))
        };
        let said = |name: &str, script: &String| (name.to_string(), script.clone());

        // Alpha's page loads: it hears the theme drawn now, then the session.
        panel.read_with(cx, |panel, _| panel.heard.try_send("alpha".into()).unwrap());
        assert_eq!(ran(cx), [said("alpha", &night), said("alpha", &no_session)]);

        // The user chooses another theme: every page hears it, unasked.
        hub.update(cx, |hub, cx| {
            hub.settings.theme = Direction::Saga.key().into();
            hub.apply_theme(cx);
        });
        assert_eq!(ran(cx), [said("alpha", &saga), said("beta", &saga)]);

        // A page that loads afterwards hears the theme chosen since.
        panel.read_with(cx, |panel, _| panel.heard.try_send("beta".into()).unwrap());
        assert_eq!(ran(cx), [said("beta", &saga), said("beta", &no_session)]);
    }

    #[gpui::test]
    fn the_head_draws_the_icon_a_page_brings_before_its_name(cx: &mut TestAppContext) {
        cx.update(ahjo_app_shell::prepare);
        let (shell, cx) =
            cx.add_window_view(|window, cx| ahjo_app_shell::start(&[toy], None, None, window, cx));
        let hub = shell.read_with(cx, |s, _| s.hub().clone());
        let host = Host::new(&hub).for_page("plugins", &[]);
        let panel = cx.update(|window, cx| cx.new(|cx| Panel::new(host, window, cx)));
        panel.update(cx, |panel, cx| {
            panel.plugins = Some(Ok(vec![Plugin {
                name: "alpha".into(),
                page: "http://127.0.0.1:1/".into(),
            }]));
            panel.show_tab("alpha", Reach::Checking, cx);
        });
        let mut say = |message: &str| {
            let Some(Said::Icon(icon)) = Said::of(message) else {
                panic!("{message} brings no icon");
            };
            let sent = ("alpha".to_string(), icon);
            panel.read_with(cx, |p, _| p.icons_heard.try_send(sent).unwrap());
            cx.run_until_parked();
            (
                cx.debug_bounds("plugin-icon-alpha"),
                cx.debug_bounds("pane-title-Alpha").expect("the name"),
            )
        };

        let (icon, name) = say(&format!("{}{}", icon::MESSAGE, icon::tests::SQUARE));
        let icon = icon.expect("the icon");
        assert!(icon.right() <= name.left(), "{icon:?} is before {name:?}");
        // Loaded again without one, it has none.
        let (icon, _) = say(icon::MESSAGE);
        assert!(icon.is_none());
        assert!(matches!(Said::of(READY), Some(Said::Ready)));
        assert!(Said::of("something of the page's own").is_none());
        let long = "A".repeat(icon::MOST + 1);
        assert!(Said::of(&format!("{}{long}", icon::MESSAGE)).is_none());
    }

    #[test]
    fn a_page_answers_where_something_takes_the_connection() {
        let listening = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listening.local_addr().unwrap().port();
        assert!(answers(&format!("http://127.0.0.1:{port}/")));
        drop(listening);
        assert!(!answers(&format!("http://127.0.0.1:{port}/")));
        assert!(!answers("http://nowhere.invalid/"));
    }
}
