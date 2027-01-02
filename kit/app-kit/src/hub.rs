//! The state the shell and every page share: the link to the nodes, the
//! settings, and the window's frame ([`AppFrame`]: the status line and
//! toast, and the one stack of popups and layers). Pages
//! reach it through their [`Host`](crate::Host); the shell holds it and
//! hears its [`HubEvent`]s. The hub never calls a page, so a page may use
//! its Host from inside its own update.

use crate::ask::{Answers, Ask};
use crate::chords::Run;
use crate::clock::hhmm;
use crate::frame::{AppFrame, Status};
use crate::host::{Node, Trouble};
use crate::link::client::{Client, LinkState, Notice};
use crate::link::fleet::Fleet;
use crate::link::socket::{Event, Net};
use crate::offers::{Offer, Offers};
use crate::panel::PartId;
use crate::panels::PanelId;
use crate::settings::{self, KnownNode, Settings};
use crate::settings_file::{self, KeepsSettings, SettingsFile};
use crate::theme::{Direction, Theme};
use ahjo_core::{Error, NodeId};
use gpui::{
    AnyEntity, AnyView, AnyWeakEntity, App, AppContext, Context, Entity, EventEmitter,
    SystemNotification, Window,
};
use std::any::{TypeId, type_name};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::SystemTime;

/// The pages a page's section of the side panel shows on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SideOn {
    /// Every page, the lender's own too: it draws the section nowhere else.
    EveryPage,
    /// Every other page: on its own the lender shows the same thing itself,
    /// so the panel would only show it twice.
    OtherPages,
    /// Only the lender's own page: what it shows is about that page, such
    /// as the card a board has open.
    OwnPage,
}

impl SideOn {
    /// Whether what page `lender` lent stands while page `shown` shows.
    pub fn stands(self, lender: &str, shown: &str) -> bool {
        match self {
            SideOn::EveryPage => true,
            SideOn::OtherPages => lender != shown,
            SideOn::OwnPage => lender == shown,
        }
    }
}

/// Which edge of the window the panel stands at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Edge {
    Left,
    #[default]
    Right,
}

impl Edge {
    /// The edge a setting names: `left`, else the right.
    pub fn named(name: &str) -> Edge {
        if name == "left" {
            Edge::Left
        } else {
            Edge::Right
        }
    }
}

/// What the shell hears from the hub, after the update that caused it.
pub enum HubEvent {
    /// A frame for the page whose kinds hold it.
    Frame {
        node: NodeId,
        kind: u8,
        body: Vec<u8>,
    },
    /// Page `to` answers this, which page `from` asked (`""`: the shell).
    Ask {
        to: &'static str,
        from: &'static str,
        ask: Ask,
    },
    /// Show this page.
    Show(&'static str),
    /// A setting page `page` declares was changed for it.
    SettingChanged(&'static str),
    /// `app.json` was edited outside the app and read again: these pages'
    /// sections changed.
    SettingsReloaded(Vec<&'static str>),
    /// What page `page` lent (its section of the side panel, or its
    /// content in the panel) opened, closed or gave way.
    Lent(&'static str),
    /// A page's key asks the panel to hide.
    HidePanel,
    /// The link to `node` changed state; `None` when the app no longer
    /// follows that node. Every page hears it.
    Link {
        node: NodeId,
        state: Option<LinkState>,
    },
}

/// What a failure the user has not closed is about.
#[derive(PartialEq)]
enum FailureOf {
    Link,
    Other,
}

pub struct Hub {
    pub fleet: Fleet,
    /// `app.json`, as the app holds it.
    pub settings: SettingsFile<Settings>,
    /// The window's stack, status line and toast.
    pub frame: Entity<AppFrame>,
    /// When the settings' theme was last said to be unknown.
    theme_unknown: Option<SystemTime>,
    /// The asks each page answers, by page id.
    answers: Vec<(&'static str, &'static [Answers])>,
    /// Nodes whose link is open, as last tracked.
    heard: HashSet<String>,
    /// Nodes said to be away.
    away: HashSet<String>,
    /// What was last said of a link: its words, and when.
    link_said: Option<(String, SystemTime)>,
    /// What a click on each desktop notification posted does, by its tag.
    clicks: HashMap<String, Run>,
    /// The read models pages share, by type.
    models: HashMap<TypeId, Model>,
    /// The sections of the side panel, by the page that lent each,
    /// with the pages each shows on.
    side: HashMap<&'static str, (AnyView, SideOn)>,
    /// The tab whose page is opening it again: what that shows next stands
    /// in its place.
    reopening: Option<String>,
    /// The user's panels, one of which shows at the window's edge.
    pub panels: crate::panels::Panels,
    /// What is there for one act and waits for the user, as its page says.
    held: Vec<crate::panel::Panel>,
    /// The panel's area: the keyboard is in the panel while it is within.
    pub panel_focus: gpui::FocusHandle,
    /// The part of it that holds what is there for one act (Send).
    pub passing_focus: gpui::FocusHandle,
    /// Each part of its tabs.
    parts_focus: HashMap<PartId, gpui::FocusHandle>,
    /// The page the window shows, as the shell last drew it.
    shown: Option<&'static str>,
    /// The user showed that page, not a command or the app's start.
    shown_by_user: bool,
    /// How often the user pressed or typed in the app.
    acts: u64,
    /// What commands asked to show while the user typed.
    offers: Offers,
    /// The views that may hold unsaved work, each with the page it is from.
    guards: Vec<Guard>,
    /// The app's own build (`AHJO_VERSION`), as its binary names it; empty
    /// when it named none.
    pub build: &'static str,
    /// The versions the app's build reaches, newest first
    /// (`ahjo_core::versions`).
    pub versions: Vec<ahjo_core::versions::Version>,
    /// How the window is captured: the platform's window, or a test's.
    pub capture: crate::capture::Capture,
    /// How the monitor under the pointer is captured, where the platform
    /// lets the app read it.
    pub capture_screen: crate::capture::CaptureScreen,
}

/// What a guarded view holds unsaved now: `None` when all is saved or the
/// view is gone.
pub type Unsaved = Rc<dyn Fn(&App) -> Option<String>>;

/// A view that may hold unsaved work: while it lives, closing the window
/// asks it first.
struct Guard {
    page: &'static str,
    view: AnyWeakEntity,
    unsaved: Unsaved,
}

/// A read model: its entity, and the page that publishes it once one has.
struct Model {
    entity: AnyEntity,
    publisher: Option<&'static str>,
}

impl EventEmitter<HubEvent> for Hub {}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

impl Hub {
    /// The hub with the settings at `settings_path` (none: nothing is
    /// kept), not yet dialling. Link events arrive on `events`.
    pub fn new(
        net: Net,
        events: async_channel::Sender<Event>,
        settings_path: Option<PathBuf>,
        cx: &mut Context<Self>,
    ) -> Self {
        let notice = match &settings_path {
            None => Some("No config folder; settings will not be kept.".to_string()),
            Some(_) => None,
        };
        let (settings, broken) = SettingsFile::load(settings_path);
        let notice = notice.or(broken.map(|e| e.message));
        let frame = cx.new(|cx| {
            let mut frame = AppFrame::default();
            if let Some(notice) = notice {
                frame.report(Status::failure(notice), cx);
            }
            frame
        });
        Self {
            fleet: Fleet::new(net, events),
            settings,
            frame,
            theme_unknown: None,
            answers: vec![],
            heard: HashSet::new(),
            away: HashSet::new(),
            link_said: None,
            clicks: HashMap::new(),
            models: HashMap::new(),
            side: HashMap::new(),
            reopening: None,
            panels: Default::default(),
            held: vec![],
            panel_focus: cx.focus_handle(),
            passing_focus: cx.focus_handle(),
            parts_focus: HashMap::new(),
            shown: None,
            shown_by_user: false,
            acts: 0,
            offers: Offers::default(),
            guards: vec![],
            build: "",
            versions: vec![],
            capture: crate::capture::none,
            capture_screen: crate::capture::no_screen,
        }
    }

    /// Draws the app in the theme the settings name, when it is not the
    /// one drawn: every window draws again. A name no direction has is
    /// reported, and the theme stays; what was said goes once a name is known.
    pub fn apply_theme(&mut self, cx: &mut Context<Self>) {
        let Some(direction) = Direction::from_key(&self.settings.theme) else {
            let text = format!(
                "No theme is called {:?}; the theme stays as it was",
                self.settings.theme
            );
            let status = Status::failure(text);
            self.theme_unknown = Some(status.at);
            return self.report(status, cx);
        };
        if let Some(at) = self.theme_unknown.take() {
            self.withdraw(at, cx);
        }
        if cx.try_global::<Theme>().map(|t| t.direction) != Some(direction) {
            cx.set_global(Theme::new(direction));
            cx.refresh_windows();
        }
    }

    /// Sizes the whole app by a zoom gesture made over no surface with a
    /// zoom of its own, keeps it and says the size it is at now. The shell
    /// draws its window at the size kept.
    pub fn zoom_app(&mut self, z: crate::zoom::Zoom, n: i32, cx: &mut Context<Self>) {
        let Some(to) = crate::zoom::app::zoomed(self.settings.size, z, n) else {
            return;
        };
        self.settings.size = to;
        self.save(cx);
        let hub = cx.entity().downgrade();
        let reset = (to != crate::zoom::app::DEFAULT).then(|| -> Run {
            Rc::new(move |_, cx| {
                let _ = hub.update(cx, |h, cx| h.zoom_app(crate::zoom::Zoom::Reset, 1, cx));
            })
        });
        self.frame.update(cx, |f, cx| {
            f.zoomed(&crate::zoom::app::words(to, cx), reset, cx)
        });
        cx.notify();
    }

    /// What each page answers, as the shell mounted them.
    pub fn set_answers(&mut self, answers: Vec<(&'static str, &'static [Answers])>) {
        self.answers = answers;
    }

    /// Follows the nodes the settings name and no others. One already
    /// followed keeps its link; the pages hear of those that went.
    pub fn connect(&mut self, cx: &mut Context<Self>) {
        let links = self.links();
        self.fleet.follow(&self.settings.dials());
        let followed = self.links();
        self.heard.retain(|node| followed.contains_key(node));
        self.away.retain(|node| followed.contains_key(node));
        self.links_changed(links, cx);
        cx.notify();
    }

    /// Dials every link again now.
    pub fn redial(&mut self, cx: &mut Context<Self>) {
        self.fleet.redial();
        cx.notify();
    }

    /// Posts a desktop notification, keeping what a click on it does.
    pub fn notify(&mut self, n: SystemNotification, click: Run, cx: &mut Context<Self>) {
        self.clicks.insert(n.tag.to_string(), click);
        cx.show_system_notification(n);
    }

    /// What a click on the notification tagged `tag` does, once.
    pub fn clicked(&mut self, tag: &str) -> Option<Run> {
        self.clicks.remove(tag)
    }

    /// A status action that dials again.
    fn reconnect(cx: &mut Context<Self>) -> (String, Run) {
        let hub = cx.entity().downgrade();
        let run: Run = Rc::new(move |_, cx| {
            let _ = hub.update(cx, |h, cx| h.redial(cx));
        });
        ("Reconnect".into(), run)
    }

    /// A link event: the fleet takes it; frames go to the pages, and what
    /// the link did is told in the status line.
    pub fn handle(&mut self, ev: Event, cx: &mut Context<Self>) {
        let link = ev.link();
        let links = self.links();
        for (node, n) in self.fleet.handle(ev) {
            self.notice(node, n, cx);
        }
        self.links_changed(links, cx);
        self.remember_nodes(cx);
        self.track(cx);
        let refused = (self.fleet.clients().iter())
            .find(|c| c.link_id() == link && c.state == LinkState::Refused)
            .map(|c| c.reason.clone().unwrap_or_default());
        if let Some(why) = refused {
            let (label, run) = Self::reconnect(cx);
            let status = Status {
                action: Some((label, run)),
                ..Status::failure(why)
            };
            self.report_link(status, cx);
        }
        cx.notify();
    }

    fn notice(&mut self, node: String, n: Notice, cx: &mut Context<Self>) {
        match n {
            Notice::Frame { kind, body } => cx.emit(HubEvent::Frame {
                node: NodeId(node),
                kind,
                body,
            }),
            Notice::Opened if Some(&node) != self.fleet.here_id().as_ref() => {}
            Notice::Opened => {
                if let Some(h) = self.fleet.here().hello.clone() {
                    let number =
                        ahjo_core::versions::of(&self.versions, &h.version).map(|v| v.number);
                    let to = format!(
                        "{}, {}",
                        self.node_called(self.fleet.here()),
                        ahjo_core::versions::build_name(number, &h.version)
                    );
                    // Connected as asked: nothing to say, unless a failure
                    // of the link stands, or another beside which the user
                    // was told that the link was lost.
                    let failed = match self.failure_stands(cx) {
                        _ if self.withdraw_unreached(&node, cx) => true,
                        Some(FailureOf::Link) => true,
                        Some(FailureOf::Other) => self.away.contains(&node),
                        None => false,
                    };
                    if !failed {
                        return;
                    }
                    let text = format!("Connected to {to}");
                    self.report_link(Status::new(text), cx);
                }
            }
        }
    }

    /// Each followed node's link state, by node.
    fn links(&self) -> BTreeMap<String, LinkState> {
        self.fleet
            .clients()
            .iter()
            .map(|c| (c.node(), c.state))
            .filter(|(n, _)| !n.is_empty())
            .collect()
    }

    /// Tells the pages of each link that changed since `before`.
    fn links_changed(&mut self, before: BTreeMap<String, LinkState>, cx: &mut Context<Self>) {
        let now = self.links();
        for (node, state) in &now {
            if before.get(node) != Some(state) {
                cx.emit(HubEvent::Link {
                    node: NodeId(node.clone()),
                    state: Some(*state),
                });
            }
        }
        for node in before.keys().filter(|n| !now.contains_key(*n)) {
            cx.emit(HubEvent::Link {
                node: NodeId(node.clone()),
                state: None,
            });
        }
    }

    /// The state of the link to `node`; `None` when the app follows no such node.
    pub fn link(&self, node: &str) -> Option<LinkState> {
        self.fleet.get(node).map(|c| c.state)
    }

    /// What the node of `client` is called: its name, or its address before
    /// it has one.
    pub fn node_called(&self, client: &Client) -> String {
        Some(settings::label(&self.settings.nodes, &client.node()))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| client.base.clone())
    }

    /// The nodes followed as last seen, by id, also while they are away.
    pub fn known_nodes(&self) -> BTreeMap<String, KnownNode> {
        (self.settings.nodes.iter())
            .filter(|(node, _)| self.fleet.get(node).is_some())
            .map(|(node, known)| (node.clone(), known.clone()))
            .collect()
    }

    /// Keeps `nodes` as each node last said it is, and where it answered.
    /// Once the first node has answered, those at no address in the
    /// settings go.
    fn remember_nodes(&mut self, cx: &mut Context<Self>) {
        let before = self.settings.nodes.clone();
        for c in self.fleet.clients() {
            let Some(h) = &c.hello else {
                continue;
            };
            for (node, known) in &mut self.settings.nodes {
                if *node != h.node && known.address == c.base {
                    known.address.clear();
                }
            }
            let known = self.settings.nodes.entry(h.node.clone()).or_default();
            known.device = h.device.clone();
            known.environment = h.environment.clone();
            known.address = c.base.clone();
        }
        if self.fleet.here().hello.is_some() {
            let kept: Vec<String> = self.settings.addresses().cloned().collect();
            (self.settings.nodes).retain(|_, known| kept.contains(&known.address));
        }
        if self.settings.nodes != before {
            self.save(cx);
        }
    }

    /// Stamps a node that stopped answering with when it was last heard,
    /// so it says since when, also after a restart; says in the status line
    /// when a node goes and comes back.
    fn track(&mut self, cx: &mut Context<Self>) {
        let now = now_ms();
        let here = self.fleet.here_id();
        for (node, state) in self.links() {
            match state {
                LinkState::Open => {
                    if self.heard.insert(node.clone()) {
                        self.withdraw_unreached(&node, cx);
                    }
                    // The first one's return is told as it connects.
                    if self.away.remove(&node) && here.as_ref() != Some(&node) {
                        let name = settings::label(&self.settings.nodes, &node);
                        self.report_link(Status::new(format!("{name} is back")), cx);
                    }
                }
                LinkState::Connecting => {}
                LinkState::Lost | LinkState::Refused => {
                    if !self.heard.remove(&node) {
                        continue;
                    }
                    if let Some(known) = self.settings.nodes.get_mut(&node) {
                        known.seen = Some(now);
                        self.save(cx);
                    }
                    let name = settings::label(&self.settings.nodes, &node);
                    let mut status = Status::new(format!(
                        "{name} offline since {} · its sessions resume when it returns",
                        hhmm(now)
                    ));
                    status.action = Some(Self::reconnect(cx));
                    self.report_link(status, cx);
                    self.away.insert(node);
                }
            }
        }
    }

    /// Says what a link did. A failure that is not about a link stays until
    /// the user closes it: the words pass beside it as a toast, once, and
    /// the device's own mark shows its state.
    fn report_link(&mut self, status: Status, cx: &mut Context<Self>) {
        let stands = self.failure_stands(cx) == Some(FailureOf::Other);
        let last = self.link_said.replace((status.text.clone(), status.at));
        if !stands {
            self.report(status, cx);
        } else if last.is_none_or(|(text, _)| text != status.text) {
            self.toast(&status.text, cx);
        }
    }

    /// Takes back what failed only because `node` was not reached, now that
    /// it is. Whether that stood on the status line.
    fn withdraw_unreached(&mut self, node: &str, cx: &mut Context<Self>) -> bool {
        let of_node = |s: &&Status| s.until_back.as_ref().is_some_and(|n| n.as_str() == node);
        let status = self.frame.read(cx).status.as_ref();
        let Some(at) = status.filter(of_node).map(|s| s.at) else {
            return false;
        };
        self.frame.update(cx, |f, cx| f.withdraw(at, cx));
        true
    }

    /// What the failure on the status line is about, if one stands there.
    fn failure_stands(&self, cx: &App) -> Option<FailureOf> {
        let stood = self.frame.read(cx).status.as_ref().filter(|s| s.failure)?;
        let of_link = self
            .link_said
            .as_ref()
            .is_some_and(|(_, at)| *at == stood.at);
        Some(match of_link {
            true => FailureOf::Link,
            false => FailureOf::Other,
        })
    }

    /// Says something on the status line.
    pub fn report(&mut self, status: Status, cx: &mut Context<Self>) {
        self.frame.update(cx, |f, cx| f.report(status, cx));
    }

    /// Takes back the status said `at`, if nothing has replaced it.
    pub fn withdraw(&mut self, at: SystemTime, cx: &mut Context<Self>) {
        self.frame.update(cx, |f, cx| f.withdraw(at, cx));
    }

    /// A moment's word.
    pub fn toast(&mut self, text: &str, cx: &mut Context<Self>) {
        self.frame.update(cx, |f, cx| f.toast(text, cx));
    }

    /// Writes the settings soon: a burst of changes is one write.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        settings_file::save(self, cx);
    }

    /// Writes what is still to be written of them now, as the app closes.
    pub fn save_now(&mut self, cx: &mut Context<Self>) -> Result<(), Error> {
        // A file open there may have moved since the panels last changed.
        self.keep_panels(cx);
        settings_file::save_now(self)
    }

    /// Reads the settings again whenever their file changes on disk, as an
    /// agent edits it.
    pub fn watch(&mut self, cx: &mut Context<Self>) {
        settings_file::watch(self, cx);
    }

    /// The read model `T`, made empty by whichever page reaches it first.
    pub fn model<T: Default + 'static>(&mut self, cx: &mut Context<Self>) -> Entity<T> {
        self.models
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Model {
                entity: cx.new(|_| T::default()).into_any(),
                publisher: None,
            })
            .entity
            .clone()
            .downcast::<T>()
            .expect("a model is kept by its own type")
    }

    /// The read model `T` for page `page` to publish; refused when another
    /// page publishes it.
    pub fn publisher<T: Default + 'static>(
        &mut self,
        page: &'static str,
        cx: &mut Context<Self>,
    ) -> Result<Entity<T>, Error> {
        let entity = self.model::<T>(cx);
        let model = self
            .models
            .get_mut(&TypeId::of::<T>())
            .expect("made just now");
        match model.publisher {
            Some(other) if other != page => Err(Error::new(
                "published_twice",
                format!("{other} and {page} both publish {}", type_name::<T>()),
            )),
            _ => {
                model.publisher = Some(page);
                Ok(entity)
            }
        }
    }

    /// Keeps `value` for the setting `key` page `page` declares, and tells
    /// the page.
    pub fn set_value(
        &mut self,
        page: &'static str,
        key: &str,
        value: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        self.settings.set_value(page, key, value);
        self.save(cx);
        cx.emit(HubEvent::SettingChanged(page));
        cx.notify();
    }

    /// Whether a view page `page` lent shows on other pages: its
    /// section of the open side panel, or its content in the open panel.
    pub fn lends(&self, page: &str) -> bool {
        (self.settings.side_open && self.side.contains_key(page))
            || self.panel().lends(page, self.shown.unwrap_or_default())
    }

    /// What is open in the panel shown, or last shown.
    pub fn panel(&self) -> &crate::panel::Parts {
        self.panels.parts()
    }

    /// Everything the panel shows beside page `page`: the content of the
    /// tab showing, and under it what is there for one act. Nothing while
    /// it is hidden.
    pub fn panel_on<'a>(&'a self, page: &'a str) -> impl Iterator<Item = &'a crate::panel::Panel> {
        self.panel().shown_on(page)
    }

    /// Changes what the panel shows. Every page whose content came or went
    /// by it hears so.
    fn change_panel(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Self)) {
        let before = self.panel_pages();
        change(self);
        self.panels.parts_mut().show_news();
        let after = self.panel_pages();
        self.lent_panel(before, after, cx);
    }

    /// Shows `panel` in a tab, and the panel with it.
    pub fn show_panel(&mut self, panel: crate::panel::Panel, cx: &mut Context<Self>) {
        // One brought back stands where its tab waited.
        if let Some(waiting) = self.reopening.take() {
            self.change_panel(cx, |h| h.panels.become_of(&waiting, panel));
            return;
        }
        // One left at a place opens there, asked for by its key too: its
        // tab comes forward, and its page opens it as if it was pressed.
        let left = (self.panels.all().iter())
            .find_map(|p| p.parts().get(&panel.name))
            .filter(|c| c.waiting.as_ref().is_some_and(|w| w.read(cx).has_a_place()))
            .cloned();
        if let Some(waiting) = left {
            let alone = waiting.on == SideOn::OwnPage;
            self.change_panel(cx, |h| {
                let page = h.shown.unwrap_or_default();
                h.panels.parts_mut().show(waiting, alone, page)
            });
            return;
        }
        // Shown again with another view, it has that one in every panel,
        // also where its tab still waits after a restart.
        (self.panels).change(&panel.name, |c| *c = panel.clone());
        // What a page shows of its own opens nothing beside other pages.
        let alone = panel.on == SideOn::OwnPage;
        self.change_panel(cx, |h| {
            let page = h.shown.unwrap_or_default();
            h.panels.parts_mut().show(panel, alone, page)
        });
    }

    /// [`Self::show_panel`] for what a command opened, not the user: a
    /// hidden panel stays hidden, and its name shows that something new
    /// waits in it.
    pub fn offer_panel(&mut self, panel: crate::panel::Panel, cx: &mut Context<Self>) {
        (self.panels).change(&panel.name, |c| *c = panel.clone());
        self.change_panel(cx, |h| {
            let page = h.shown.unwrap_or_default();
            h.panels.parts_mut().offer(panel, page)
        });
    }

    /// What is there for one act waits for the user until
    /// [`Self::let_go_panel`]: out of view, the name of the panel shown, or
    /// last shown, says so, and a press there shows it.
    pub fn hold_panel(&mut self, panel: crate::panel::Panel, cx: &mut Context<Self>) {
        self.held.retain(|p| p.name != panel.name);
        self.held.push(panel);
        cx.notify();
    }

    pub fn let_go_panel(&mut self, name: &str, cx: &mut Context<Self>) {
        self.held.retain(|p| p.name != name);
        cx.notify();
    }

    pub fn holds_panel(&self, name: &str) -> bool {
        self.held.iter().any(|p| p.name == name)
    }

    /// What is held and out of view.
    pub fn held_panel(&self) -> Option<&crate::panel::Panel> {
        let page = self.shown.unwrap_or_default();
        self.held
            .iter()
            .find(|p| !self.panel().shows(&p.name, page))
    }

    /// Whether something waits for the user in panel `id`.
    pub fn has_news(&self, id: PanelId) -> bool {
        let has_news = |p: &crate::panels::NamedPanel| p.parts().has_news();
        self.panels.get(id).is_some_and(has_news)
            || self.panels.current().id() == id && self.held_panel().is_some()
    }

    /// What is shown until [`Self::reopened`] stands in the place of the
    /// tab of `name`, which waits for it.
    pub fn reopens(&mut self, name: &str) {
        self.reopening = Some(name.to_owned());
    }

    /// Whether what [`Self::reopens`] waited for was shown.
    pub fn reopened(&mut self) -> bool {
        self.reopening.take().is_none()
    }

    /// Keeps the panels as they are now for the next run.
    pub fn keep_panels(&mut self, cx: &mut Context<Self>) {
        let now = crate::kept_panels::KeptPanels::of(&self.panels, cx);
        if self.settings.panels != now {
            self.settings.panels = now;
            self.save(cx);
        }
    }

    /// Whether the panel stands beside the page shown.
    pub fn panel_is_open(&self) -> bool {
        self.panel_stands_on(self.shown.unwrap_or_default())
    }

    /// Whether the panel stands beside page `page`: its tabs, the list of
    /// what can be opened while none of them stands there, or what is there
    /// for one act.
    fn panel_stands_on(&self, page: &str) -> bool {
        self.panel().tabs_stand_open(page) || self.panel().passing_on(page).is_some()
    }

    /// Shows the user's panel `id` in the place of the one shown.
    pub fn go_to_panel(&mut self, id: PanelId, cx: &mut Context<Self>) {
        self.change_panel(cx, |h| h.panels.go_to(id));
    }

    /// Makes an empty panel and shows it.
    pub fn add_panel(&mut self, cx: &mut Context<Self>) -> PanelId {
        let mut id = self.panels.current().id();
        self.change_panel(cx, |h| id = h.panels.add());
        id
    }

    pub fn rename_panel(&mut self, id: PanelId, name: &str, cx: &mut Context<Self>) {
        self.panels.rename(id, name);
        cx.notify();
    }

    /// Takes panel `id` away with its tabs, unasked.
    pub fn drop_panel(&mut self, id: PanelId, cx: &mut Context<Self>) {
        self.change_panel(cx, |h| h.panels.remove(id));
    }

    /// Moves the tab of `name` from the panel shown to panel `id`.
    pub fn move_to_panel(&mut self, name: &str, id: PanelId, cx: &mut Context<Self>) {
        self.change_panel(cx, |h| {
            h.panels.move_to(name, id, h.shown.unwrap_or_default())
        });
    }

    /// Brings content `name` forward, if it is open.
    pub fn select_panel(&mut self, name: &str, cx: &mut Context<Self>) {
        self.change_panel(cx, |h| h.panels.select(name, h.shown.unwrap_or_default()));
    }

    /// Brings content `name` forward where it is opened anew, if it is open:
    /// in another part than the one it is opened from.
    pub fn bring_panel(&mut self, name: &str, cx: &mut Context<Self>) {
        // One brought back is open already, under another name.
        if let Some(waiting) = self.reopening.take() {
            self.panel_gives_way(&waiting, name, cx);
            return;
        }
        self.change_panel(cx, |h| h.panels.bring(name, h.shown.unwrap_or_default()));
    }

    /// The keyboard's place in part `part` of the panel.
    pub fn part_focus(&mut self, part: PartId, cx: &mut Context<Self>) -> gpui::FocusHandle {
        let panels = &self.panels;
        self.parts_focus.retain(|id, _| panels.has_part(*id));
        let focus = self.parts_focus.entry(part);
        focus.or_insert_with(|| cx.focus_handle()).clone()
    }

    /// The part of the panel the keyboard is in.
    pub fn focused_part(&self, window: &gpui::Window, cx: &gpui::App) -> Option<PartId> {
        let mut parts = self.parts_focus.iter();
        parts
            .find(|(_, focus)| focus.contains_focused(window, cx))
            .map(|(id, _)| *id)
    }

    /// The user pressed or typed in part `part` of the panel, or elsewhere.
    pub fn act_in_panel(&mut self, part: Option<PartId>) {
        self.acts += 1;
        self.panels.parts_mut().act_in(part);
    }

    /// Puts the tab of `name` in a part of its own above or below `part`.
    pub fn split_panel(
        &mut self,
        name: &str,
        part: PartId,
        beside: crate::panel::Beside,
        cx: &mut Context<Self>,
    ) {
        self.change_panel(cx, |h| {
            let page = h.shown.unwrap_or_default();
            h.panels.parts_mut().split(name, part, beside, page)
        });
    }

    /// Moves the tab of `name` to `part`.
    pub fn move_panel(&mut self, name: &str, part: PartId, cx: &mut Context<Self>) {
        self.change_panel(cx, |h| h.panels.parts_mut().move_to(name, part));
    }

    /// Shares the height of parts anew, by the height each is given.
    pub fn share_panel(&mut self, heights: &[(PartId, f32)], cx: &mut Context<Self>) {
        self.panels.parts_mut().share_out(heights);
        cx.notify();
    }

    /// Keeps the tab of content `name`, merely clicked until now.
    pub fn keep_panel(&mut self, name: &str, cx: &mut Context<Self>) {
        if self.panels.keep(name) {
            cx.notify();
        }
    }

    /// Closes content `name` in every panel, as its page asks: of tabs, the
    /// one shown before it shows, or the panel hides when none is left.
    pub fn remove_panel(&mut self, name: &str, cx: &mut Context<Self>) {
        self.change_panel(cx, |h| h.panels.remove_content(name));
    }

    /// Closes content `name` in the panel shown alone, as the user asks.
    pub fn close_tab(&mut self, name: &str, cx: &mut Context<Self>) {
        self.change_panel(cx, |h| h.panels.parts_mut().remove(name));
    }

    /// Content `name` is the same thing as `to`: its tabs are `to`'s.
    pub fn panel_gives_way(&mut self, name: &str, to: &str, cx: &mut Context<Self>) {
        self.change_panel(cx, |h| h.panels.give_way(name, to));
    }

    /// Shows or hides the panel's tabs, all kept. What is there for one act
    /// stays: the shell closes it first.
    pub fn set_panel_open(&mut self, open: bool, cx: &mut Context<Self>) {
        self.change_panel(cx, |h| h.panels.parts_mut().set_open(open));
    }

    /// The pages whose content shows in the panel.
    fn panel_pages(&self) -> Vec<&'static str> {
        self.panel_on(self.shown.unwrap_or_default())
            .map(|p| p.page)
            .collect()
    }

    fn lent_panel(
        &mut self,
        before: Vec<&'static str>,
        after: Vec<&'static str>,
        cx: &mut Context<Self>,
    ) {
        for page in before.iter().chain(&after) {
            cx.emit(HubEvent::Lent(page));
        }
        // Even when the same page shows: the shell looks where the
        // keyboard was.
        if before.is_empty() && after.is_empty() {
            cx.emit(HubEvent::Lent(""));
        }
        cx.notify();
    }

    /// The panel's width beside page `page`: the wide one as dragged while
    /// content that shows stands in columns, else the one as dragged;
    /// `None` while it shows nothing there.
    pub fn panel_room(&self, page: &str) -> Option<f32> {
        self.panel_stands_on(page).then(|| {
            if self.panel_on(page).any(|p| p.wide) {
                self.settings.wide_panel_width
            } else {
                self.settings.panel_width
            }
        })
    }

    /// Content `name` stands in columns while `wide`, wherever it is in the
    /// panel; it keeps its place.
    pub fn set_panel_wide(&mut self, name: &str, wide: bool, cx: &mut Context<Self>) {
        let mut is_changed = false;
        self.panels.change(name, |panel| {
            is_changed |= panel.wide != wide;
            panel.wide = wide;
        });
        if is_changed {
            cx.notify();
        }
    }

    /// A size in the settings as `set` leaves it; `keep` writes it for the
    /// next run.
    pub fn set_size(
        &mut self,
        keep: bool,
        cx: &mut Context<Self>,
        set: impl FnOnce(&mut Settings),
    ) {
        set(&mut self.settings);
        if keep {
            self.save(cx);
        }
        cx.notify();
    }

    /// What a grip ([`crate::widgets::grip`]) hands on, put in the settings
    /// by `set`.
    pub fn on_sized<F>(
        hub: &Entity<Self>,
        set: F,
    ) -> impl Fn(Option<f32>, bool, &mut Window, &mut App) + use<F>
    where
        F: Fn(&mut Settings, Option<f32>) + 'static,
    {
        let hub = hub.clone();
        move |size, keep, _, cx| {
            hub.update(cx, |h, cx| {
                h.set_size(keep, cx, |settings| set(settings, size))
            })
        }
    }

    /// The width the side panel takes from the window: as dragged while
    /// open, the narrow edge while put away.
    pub fn side_room(&self) -> f32 {
        if self.settings.side_open {
            self.settings.side_width
        } else {
            crate::theme::size::SIDE_SHUT
        }
    }

    /// The page the window shows.
    pub fn shown(&self) -> Option<&'static str> {
        self.shown
    }

    /// How often the user has pressed or typed in the app.
    pub fn acts(&self) -> u64 {
        self.acts
    }

    /// Whether the user showed the page shown, not a command or the app's
    /// start.
    pub fn shown_by_user(&self) -> bool {
        self.shown_by_user
    }

    pub fn offers(&self) -> &Offers {
        &self.offers
    }

    /// `offer` waits for the user.
    pub fn offer(&mut self, offer: Offer, cx: &mut Context<Self>) {
        self.offers.add(offer);
        cx.notify();
    }

    /// The first that waits on `page`: the user goes to it.
    pub fn take_offer(&mut self, page: &str, cx: &mut Context<Self>) -> Option<Offer> {
        let offer = self.offers.take(page)?;
        cx.notify();
        Some(offer)
    }

    /// `offer` was shown some other way.
    pub fn forget_offer(&mut self, offer: &Offer, cx: &mut Context<Self>) {
        if self.offers.forget(offer) {
            cx.notify();
        }
    }

    /// The shell shows page `page`, `by_user` or not. The tab that shows in
    /// the panel may change with it: a tab shows only beside the pages its
    /// content stands on.
    pub fn set_shown(&mut self, page: Option<&'static str>, by_user: bool, cx: &mut Context<Self>) {
        let before = self.panel_pages();
        self.shown_by_user = by_user;
        self.shown = page;
        if let Some(page) = page {
            self.forget_offer(&Offer { page, reveal: None }, cx);
        }
        let after = self.panel_pages();
        if before != after {
            self.lent_panel(before, after, cx);
        }
    }

    /// Page `page`'s section of the side panel, and the pages it shows on.
    pub fn side(&self, page: &str) -> Option<(AnyView, SideOn)> {
        self.side.get(page).cloned()
    }

    /// Puts `view` in the side panel as page `page`'s section, shown on
    /// the pages `on` says, or takes its section out.
    pub fn set_side(
        &mut self,
        page: &'static str,
        view: Option<(AnyView, SideOn)>,
        cx: &mut Context<Self>,
    ) {
        match view {
            Some(view) => self.side.insert(page, view),
            None => self.side.remove(page),
        };
        cx.emit(HubEvent::Lent(page));
        cx.notify();
    }

    /// Opens or puts away the side panel, kept for the next run.
    pub fn set_side_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.settings.side_open == open {
            return;
        }
        self.settings.side_open = open;
        self.save(cx);
        let lenders: Vec<&'static str> = self.side.keys().copied().collect();
        for page in lenders {
            cx.emit(HubEvent::Lent(page));
        }
        cx.notify();
    }

    /// Asks `unsaved` about `view`, of page `page`, whenever the window
    /// would close, until `view` is gone.
    pub fn guard_close(&mut self, page: &'static str, view: AnyWeakEntity, unsaved: Unsaved) {
        self.guards.retain(|g| g.view.is_upgradable());
        self.guards.push(Guard {
            page,
            view,
            unsaved,
        });
    }

    /// What every live view holds unsaved now, by the page it is from, in
    /// the order they were guarded.
    pub fn unsaved(&self, cx: &App) -> Vec<(&'static str, String)> {
        self.guards
            .iter()
            .filter_map(|g| (g.unsaved)(cx).map(|label| (g.page, label)))
            .collect()
    }

    /// Hands `ask`, from page `from`, to the page that answers it. When
    /// none does, the status line says so and so does the error.
    pub fn ask(
        &mut self,
        from: &'static str,
        ask: Ask,
        cx: &mut Context<Self>,
    ) -> Result<(), Error> {
        let to = self
            .answers
            .iter()
            .find(|(_, a)| a.iter().any(|a| ask.answered_by(a)))
            .map(|(id, _)| *id);
        match to {
            Some(to) => {
                cx.emit(HubEvent::Ask { to, from, ask });
                Ok(())
            }
            None => {
                let e = Error::new(
                    ahjo_core::unanswered::UNANSWERED,
                    format!("Nothing here can {}.", ask.describe()),
                );
                self.report(Status::failure(e.message.clone()), cx);
                Err(e)
            }
        }
    }

    /// The nodes that answer now, in the settings' order.
    pub fn live_nodes(&self) -> Vec<Node> {
        self.fleet
            .clients()
            .iter()
            .filter(|c| c.state == LinkState::Open && c.hello.is_some())
            .filter_map(|c| self.node_of(c))
            .collect()
    }

    /// Every node followed that has said which it is, in the settings'
    /// order, answering or not.
    pub fn followed(&self) -> Vec<Node> {
        (self.fleet.clients().iter())
            .filter_map(|c| self.node_of(c))
            .collect()
    }

    /// The node of `client` as it last said it is.
    fn node_of(&self, client: &Client) -> Option<Node> {
        let id = client.node();
        let (device, environment) = match &client.hello {
            Some(hello) => (hello.device.clone(), hello.environment.clone()),
            None => {
                let known = self.settings.nodes.get(&id)?;
                (known.device.clone(), known.environment.clone())
            }
        };
        Some(Node {
            name: settings::label(&self.settings.nodes, &id),
            id: NodeId(id),
            device,
            environment,
            trouble: match client.state {
                LinkState::Refused => Some(Trouble::Refused),
                _ => client.is_offline().then_some(Trouble::Offline),
            },
        })
    }

    /// The areas every node reached has turned off; none before any hello.
    pub fn areas_off(&self) -> Vec<String> {
        let hellos: Vec<_> = self
            .fleet
            .clients()
            .iter()
            .filter_map(|c| c.hello.as_ref())
            .collect();
        let Some(first) = hellos.first() else {
            return vec![];
        };
        first
            .off
            .iter()
            .filter(|a| hellos.iter().all(|h| h.off.contains(a)))
            .cloned()
            .collect()
    }
}

impl KeepsSettings for Hub {
    type Value = Settings;

    fn settings_file(&mut self) -> &mut SettingsFile<Settings> {
        &mut self.settings
    }

    fn settings_failed(&mut self, error: Error, cx: &mut Context<Self>) {
        self.report(Status::failure(error.message), cx);
    }

    /// An edit made outside the app replaced the settings: the nodes are
    /// followed as it names them, the theme drawn, and every page whose
    /// section changed hears it.
    fn settings_reloaded(&mut self, old: Settings, cx: &mut Context<Self>) {
        // The panels are as the user has them here, whatever the file says.
        if self.settings.panels != old.panels {
            self.settings.panels.clone_from(&old.panels);
            // Written with the next change or as the app closes: two apps on
            // one file would otherwise answer each other's writes for ever.
            self.settings.write_at_close();
        }
        let changed: Vec<&'static str> = self
            .answers
            .iter()
            .map(|(id, _)| *id)
            .filter(|id| old.sections.get(*id) != self.settings.sections.get(*id))
            .collect();
        let nodes = |s: &Settings| (s.node.clone(), s.others.clone(), s.off.clone());
        if nodes(&old) != nodes(&self.settings) {
            self.connect(cx);
        }
        let is_theme_known = Direction::from_key(&self.settings.theme).is_some();
        if old.theme != self.settings.theme || !is_theme_known {
            self.apply_theme(cx);
        }
        cx.emit(HubEvent::SettingsReloaded(changed));
        if !is_theme_known {
            // What was said of it stays to be read.
            return;
        }
        let path = self
            .settings
            .path()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        self.report(Status::new(format!("Settings read again from {path}")), cx);
    }
}
