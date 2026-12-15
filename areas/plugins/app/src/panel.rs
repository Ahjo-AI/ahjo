//! A plugin's page in the window's panel: in the kit's web view, loaded
//! from the plugin's own address, on Windows; in the browser on Linux,
//! which has none (ADR 0006). Whether its program answers is checked each
//! time it opens, and said with the address when it does not.

use crate::fact::{self, Fact, READY, READY_SCRIPT};
use crate::look;
use ahjo_app_kit::Host;
use ahjo_app_kit::frame::Status;
use ahjo_app_kit::panel::PanelView;
use ahjo_app_kit::theme::{Theme, theme};
use ahjo_app_kit::web_view::{self, WebSurface, WebViewSetup};
use ahjo_app_kit::widgets::{kit, pane};
use ahjo_core::NodeId;
use ahjo_plugins_contract::{Plugin, PluginList};
use ahjo_terminals_contract::SessionList;
use gpui::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, IntoElement, ParentElement, Render,
    Styled, Window, div, prelude::*, px,
};
use std::collections::HashMap;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

/// The plugin's content in the window's panel.
const PANEL: &str = "plugin";

/// How long its program has to take the connection.
const REACH: Duration = Duration::from_secs(2);

/// Whether the shown plugin's program answers at its address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Reach {
    Checking,
    Answers,
    Silent,
}

pub struct Panel {
    host: Host,
    /// What the serving node's config names; `None` until it answered.
    plugins: Option<Result<Vec<Plugin>, String>>,
    /// The plugin shown, by name, and whether it answers.
    shown: Option<(String, Reach)>,
    /// A plugin to show once the plugins are read: `Some(None)` is the
    /// last shown or the first.
    pending: Option<Option<String>>,
    /// Each plugin's web view, kept while the app runs so switching back
    /// finds its page as it was.
    surfaces: HashMap<String, WebSurface>,
    /// The session every page was last told. The theme needs no such
    /// memory: it is told whenever it is set.
    told: Option<Fact>,
    /// What was run in which plugin's page, in order.
    #[cfg(test)]
    ran: Vec<(String, String)>,
    sessions: Option<Entity<SessionList>>,
    /// Stands for the page's keyboard: an Escape it leaves comes here.
    focus: FocusHandle,
    /// Which reach check is the latest.
    check: u64,
    heard: async_channel::Sender<String>,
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
        Self {
            host,
            plugins: None,
            shown: None,
            pending: None,
            surfaces: HashMap::new(),
            told: None,
            #[cfg(test)]
            ran: vec![],
            sessions,
            focus: cx.focus_handle(),
            check: 0,
            heard,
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
                if let Some(name) = panel.pending.take() {
                    panel.show(name, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Ctrl+Shift+U: the panel shows the last plugin shown, or the first; or it
    /// is put away.
    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.host.panel_shows(PANEL, cx) {
            self.host.put_panel_away(cx);
            return;
        }
        self.open(None, window, cx);
    }

    /// Shows plugin `name` (or the last shown, or the first) in the panel,
    /// reading the plugins afresh first.
    pub fn open(&mut self, name: Option<String>, _: &mut Window, cx: &mut Context<Self>) {
        self.pending = Some(name);
        self.read_plugins(cx);
    }

    fn show(&mut self, name: Option<String>, cx: &mut Context<Self>) {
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
        let plugin = match name {
            Some(name) => match ahjo_plugins_contract::find(plugins, &name) {
                Ok(found) => Some(found.clone()),
                Err(e) => {
                    self.host.report(Status::failure(e.message), cx);
                    return;
                }
            },
            None => self
                .shown
                .as_ref()
                .and_then(|(shown, _)| plugins.iter().find(|p| &p.name == shown))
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
        self.shown = Some((plugin.name.clone(), Reach::Checking));
        self.tell_all(cx);
        if !self.host.panel_shows(PANEL, cx) {
            let me = cx.entity();
            self.host
                .show_panel(ahjo_app_kit::panel::Panel::new(PANEL, me), cx);
        }
        self.reach(plugin, cx);
        cx.notify();
    }

    /// Checks that the plugin's program answers at its address, off the
    /// app's thread; then shows its page, or says it does not answer.
    fn reach(&mut self, plugin: Plugin, cx: &mut Context<Self>) {
        self.check += 1;
        let check = self.check;
        let page = plugin.page.clone();
        let answering = cx.background_spawn(async move { answers(&page) });
        cx.spawn(async move |this, cx| {
            let answers = answering.await;
            let _ = this.update(cx, |panel, cx| {
                if panel.check != check
                    || panel.shown.as_ref().map(|(n, _)| n) != Some(&plugin.name)
                {
                    return;
                }
                panel.shown = Some((
                    plugin.name.clone(),
                    if answers {
                        Reach::Answers
                    } else {
                        Reach::Silent
                    },
                ));
                if answers && !web_view::SHOWS_INSIDE {
                    cx.open_url(&plugin.page);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn plugin(&self) -> Option<(&Plugin, Reach)> {
        let (name, reach) = self.shown.as_ref()?;
        let plugins = self.plugins.as_ref()?.as_ref().ok()?;
        Some((plugins.iter().find(|p| &p.name == name)?, *reach))
    }

    fn body(&mut self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some((plugin, reach)) = self.plugin() else {
            return pane::empty(t, "Reading the plugins…", None).into_any_element();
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
                            panel.shown = Some((plugin.name.clone(), Reach::Checking));
                            panel.reach(plugin.clone(), cx);
                            cx.notify();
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
            Reach::Answers => self.page(&plugin, t, cx),
        }
    }

    /// The plugin's page in the web view, or why the view did not open.
    fn page(&mut self, plugin: &Plugin, t: &Theme, cx: &App) -> AnyElement {
        let surface = self.surfaces.entry(plugin.name.clone()).or_default();
        surface.panel_key(self.host.shortcuts_on(cx).then_some(crate::PANEL_KEY));
        if let Some(failed) = surface.failed() {
            return pane::empty(
                t,
                format!("The page could not open: {}", failed.message),
                None,
            )
            .into_any_element();
        }
        let heard = self.heard.clone();
        let name = plugin.name.clone();
        let focus = self.focus.clone();
        div()
            .size_full()
            .debug_selector(|| "plugin-page".into())
            .child(surface.element(plugin.page.clone(), move || {
                WebViewSetup {
                    data_dir: std::env::var_os("LOCALAPPDATA")
                        .map(|d| std::path::PathBuf::from(d).join("Ahjo").join("plugins-web")),
                    script: Some(READY_SCRIPT.into()),
                    on_message: Some(Box::new(move |message| {
                        if message == READY {
                            let _ = heard.try_send(name.clone());
                        }
                    })),
                    focus: Some(focus),
                    ..WebViewSetup::default()
                }
            }))
            .into_any_element()
    }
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

impl PanelView for Panel {
    fn head(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx).clone();
        let shown = self.shown.as_ref().map(|(n, _)| n.clone());
        let plugins = match &self.plugins {
            Some(Ok(plugins)) => plugins.clone(),
            _ => vec![],
        };
        let mut head = div().flex().items_center().gap(px(6.)).min_w_0().flex_1();
        // One plugin is named; several are a switch, the shown one chosen.
        if plugins.len() <= 1 {
            head = head.child(pane::title(&t, shown.clone().unwrap_or("Plugin".into())));
        } else {
            for plugin in plugins {
                let name = plugin.name.clone();
                let chosen = shown.as_ref() == Some(&name);
                let selector = format!("plugin-{name}");
                head = head.child(
                    kit::option(&t, selector.clone(), name.clone(), chosen)
                        .debug_selector(move || selector)
                        .on_click(
                            cx.listener(move |panel, _, _, cx| panel.show(Some(name.clone()), cx)),
                        ),
                );
            }
        }
        head.into_any_element()
    }

    fn focus(&self, _: &App) -> Option<FocusHandle> {
        Some(self.focus.clone())
    }
}

impl Render for Panel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        div()
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .child(self.body(&t, cx))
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
