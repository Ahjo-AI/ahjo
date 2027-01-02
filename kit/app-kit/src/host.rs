//! What a page reaches the rest of the app through: its [`Host`], a cheap
//! handle on the [`Hub`]. A page never holds the shell; what it asks of
//! the shell arrives there as a [`HubEvent`](crate::hub::HubEvent), after
//! the page's own update is over.

use crate::ask::Ask;
use crate::column::Column;
use crate::frame::{AppFrame, Layer, Status, Surface};
use crate::hub::{Hub, HubEvent};
use crate::link::client::LinkState;
use crate::link::http;
use crate::link::socket::Tap;
use crate::menu::{Menu, MenuRow};
use crate::offers::Offer;
use crate::popup::{Popup, PopupId, Spot};
use crate::settings::KnownNode;
use ahjo_core::frame::{Kinds, owns};
use ahjo_core::unanswered::{CLOSED, INVALID_RESPONSE, NotConfirmed, UNANSWERED, UNREACHABLE};
use ahjo_core::{Error, NodeId, TypedCommand};
use gpui::{AnyView, App, Context, Entity, SystemNotification, Task, WeakEntity, Window};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

/// A page's handle on the hub. Cloning it is cheap.
#[derive(Clone)]
pub struct Host {
    page: &'static str,
    /// The page's frame kinds: all its taps see.
    kinds: Kinds,
    hub: WeakEntity<Hub>,
}

/// A node that answers now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    pub id: NodeId,
    /// What it is called on screen (`settings::label`).
    pub name: String,
    pub device: String,
    pub environment: String,
    /// What keeps it from being linked: only [`Host::followed`] lists such
    /// a node.
    pub trouble: Option<Trouble>,
}

/// Why a node followed is not linked now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// It stopped answering.
    Offline,
    /// It answers, but this app and it cannot link (another version, say):
    /// what is asked of it alone may still be done.
    Refused,
}

impl Trouble {
    /// What is said of it beside the node's name.
    pub fn word(self) -> &'static str {
        match self {
            Trouble::Offline => "offline",
            Trouble::Refused => "refused",
        }
    }
}

/// What the window shows and runs, as a report names it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowState {
    /// The app's build; empty when its binary named none.
    pub app_build: &'static str,
    /// The node the app is served by: its id, address and build, once it
    /// has said hello.
    pub node_id: String,
    pub node_url: String,
    pub node_build: String,
    /// The page shown.
    pub page: Option<&'static str>,
    /// The panel's contents that show beside the page (`<page>/<name>`), and
    /// whether the panel is open or hidden.
    pub panel: Vec<String>,
    pub panel_is_open: bool,
    /// Whether the side panel at the left is open or put away to its edge.
    pub side_is_open: bool,
    /// The popups and layers open over the page, oldest first.
    pub surfaces: Vec<String>,
    /// The window's size in its own pixels, and the display's scale.
    pub width: f32,
    pub height: f32,
    pub scale: f32,
}

/// An HTTP request to a node.
#[derive(Clone, Debug)]
pub struct Request {
    /// The node it is for; empty for the first one.
    pub node: NodeId,
    pub method: &'static str,
    pub path: String,
    pub headers: Vec<(String, String)>,
    /// Its content type and bytes.
    pub body: Option<(String, Vec<u8>)>,
    /// How long the node may take to answer.
    pub within: Duration,
}

impl Request {
    pub fn new(method: &'static str, node: NodeId, path: impl Into<String>) -> Self {
        Self {
            node,
            method,
            path: path.into(),
            headers: vec![],
            body: None,
            within: http::ANSWER,
        }
    }

    pub fn get(node: NodeId, path: impl Into<String>) -> Self {
        Self::new("GET", node, path)
    }

    pub fn json(mut self, body: &serde_json::Value) -> Self {
        self.body = Some(("application/json".into(), body.to_string().into_bytes()));
        self
    }

    pub fn header(mut self, name: impl Into<String>, value: impl Into<String>) -> Self {
        self.headers.push((name.into(), value.into()));
        self
    }

    /// For an action the node may take longer to answer.
    pub fn within(mut self, within: Duration) -> Self {
        self.within = within;
        self
    }
}

/// A node's answer: its status and body, whatever the status.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }

    /// The node's `{error}` words for a failed answer, or its status.
    pub fn error_text(&self) -> String {
        http::error_text(self.status, &self.body)
    }
}

/// The nodes as the app reached them when it was taken
/// ([`Host::reach`]): what is sent through it goes to the node it names, at
/// that node's own address. It works from any thread.
#[derive(Clone)]
pub struct Reach {
    /// The first one first.
    nodes: Vec<Reached>,
    rt: tokio::runtime::Handle,
}

/// A node in a [`Reach`].
#[derive(Clone)]
struct Reached {
    id: String,
    /// What it is called on screen; its address until it has said who it is.
    name: String,
    base: String,
    /// Whether it had stopped answering when the [`Reach`] was taken.
    is_offline: bool,
}

impl Reached {
    /// What every page says of a request this node did not answer.
    fn no_answer(&self, e: http::NoAnswer) -> Error {
        let code = if e.maybe_done {
            UNANSWERED
        } else {
            UNREACHABLE
        };
        let (name, why) = (&self.name, ahjo_core::plain(&e.message));
        let words = if self.is_offline {
            format!("{name} is offline")
        } else {
            format!("{name} did not answer: {why}")
        };
        Error::new(code, words)
    }
}

impl Reach {
    /// `node` as it is reached; empty names the first one.
    fn to(&self, node: &NodeId) -> Result<&Reached, Error> {
        (self.nodes.iter())
            .find(|n| node.as_str().is_empty() || n.id == node.as_str())
            .ok_or_else(|| Error::new(UNREACHABLE, "Ahjo is not connected to that node."))
    }

    /// Reads what the GET `r` asks for, its body to come as it is sent
    /// ([`http::Streamed`]): `unreachable` when no answer began.
    pub fn open(
        &self,
        r: Request,
    ) -> impl std::future::Future<Output = Result<http::Streamed, Error>> + Send + 'static {
        let reach = self.clone();
        let opened = self.rt.spawn(async move {
            let to = reach.to(&r.node)?;
            let headers: Vec<(&str, &str)> = r
                .headers
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect();
            let opened = http::open(&to.base, &r.path, &headers, r.within).await;
            opened.map_err(|e| to.no_answer(e))
        });
        async move { (opened.await).map_err(|e| Error::new(UNREACHABLE, e.to_string()))? }
    }

    /// Whether `node`'s files are this computer's own: it is reached on
    /// this computer's own address.
    pub fn on_this_computer(&self, node: &str) -> bool {
        let Ok(Reached { base, .. }) = self.to(&NodeId(node.to_string())) else {
            return false;
        };
        let host = base
            .split_once("://")
            .map_or(base.as_str(), |(_, rest)| rest)
            .split('/')
            .next()
            .unwrap_or_default();
        let host = match host.rsplit_once(':') {
            Some((h, port)) if port.chars().all(|c| c.is_ascii_digit()) => h,
            _ => host,
        };
        let host = host.trim_start_matches('[').trim_end_matches(']');
        host == "localhost"
            || host
                .parse::<std::net::IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
    }

    /// Runs `work` on the link's own threads, where reads are sent.
    pub fn spawn(&self, work: impl std::future::Future<Output = ()> + Send + 'static) {
        self.rt.spawn(work);
    }
}

impl Host {
    /// The shell's own handle on `hub`; pages get theirs from [`crate::mount`].
    pub fn new(hub: &Entity<Hub>) -> Self {
        Self {
            page: "",
            kinds: &[],
            hub: hub.downgrade(),
        }
    }

    pub fn page(&self) -> &'static str {
        self.page
    }

    /// The same hub, for page `page`, whose frame kinds are `kinds`.
    pub fn for_page(&self, page: &'static str, kinds: Kinds) -> Host {
        Host {
            page,
            kinds,
            hub: self.hub.clone(),
        }
    }

    fn read<R>(&self, cx: &App, f: impl FnOnce(&Hub) -> R) -> Option<R> {
        self.hub.upgrade().map(|h| f(h.read(cx)))
    }

    fn update<R>(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut Hub, &mut Context<Hub>) -> R,
    ) -> Option<R> {
        self.hub.update(cx, f).ok()
    }

    /// The window's frame: its stack, status line and toast.
    pub fn frame(&self, cx: &App) -> Option<Entity<AppFrame>> {
        self.read(cx, |h| h.frame.clone())
    }

    fn read_frame<R>(&self, cx: &App, f: impl FnOnce(&AppFrame) -> R) -> Option<R> {
        self.frame(cx).map(|frame| f(frame.read(cx)))
    }

    fn update_frame<R>(
        &self,
        cx: &mut App,
        f: impl FnOnce(&mut AppFrame, &mut Context<AppFrame>) -> R,
    ) -> Option<R> {
        self.frame(cx).map(|frame| frame.update(cx, f))
    }

    /// How often the user has pressed or typed in the app: the same as
    /// before, they did nothing since.
    pub fn acts(&self, cx: &App) -> u64 {
        self.read(cx, Hub::acts).unwrap_or_default()
    }

    /// Whether the user showed the page shown now, not a command or the
    /// app's start.
    pub fn shown_by_user(&self, cx: &App) -> bool {
        self.read(cx, Hub::shown_by_user).unwrap_or_default()
    }

    /// The nodes that answer now, in the settings' order.
    pub fn nodes(&self, cx: &App) -> Vec<Node> {
        self.read(cx, Hub::live_nodes).unwrap_or_default()
    }

    /// Every node the app follows, in the settings' order, also one that is
    /// away or still being dialled; not one the user hid, nor an address no
    /// node has answered at yet.
    pub fn followed(&self, cx: &App) -> Vec<Node> {
        self.read(cx, Hub::followed).unwrap_or_default()
    }

    /// Whether `node` is followed and stopped answering. One that was
    /// refused is not offline: it may still do what it is asked.
    pub fn is_offline(&self, node: &str, cx: &App) -> bool {
        self.read(cx, |h| h.fleet.get(node).is_some_and(|c| c.is_offline()))
            .unwrap_or(false)
    }

    /// The node a page starts on, or makes something on, until the user
    /// picks another: the first in the settings that answers. While one
    /// before it is still being dialled for the first time there is none, so
    /// a slow first node does not lose its place.
    pub fn first(&self, cx: &App) -> Option<NodeId> {
        self.read(cx, |h| {
            (h.fleet.clients().iter())
                .find(|c| matches!(c.state, LinkState::Open | LinkState::Connecting))
                .filter(|c| c.state == LinkState::Open)
                .map(|c| NodeId(c.node()))
        })
        .flatten()
    }

    /// The first node in the settings, answering or not; `None` until it has
    /// said which it is.
    pub fn here(&self, cx: &App) -> Option<NodeId> {
        self.read(cx, |h| h.fleet.here_id().map(NodeId)).flatten()
    }

    /// What `node` is called on screen, also while it is away.
    pub fn node_name(&self, node: &str, cx: &App) -> String {
        self.read(cx, |h| crate::settings::label(&h.settings.nodes, node))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| node.to_owned())
    }

    /// Sends `r` and hands back the node's answer, or why there was none:
    /// `unreachable` when it went nowhere, `unanswered` when it may have
    /// reached the node (a write's outcome is unknown, not failed).
    pub fn request(&self, r: Request, cx: &mut App) -> Task<Result<Answer, Error>> {
        let Some(reach) = self.reach(cx) else {
            return Task::ready(Err(Error::new(CLOSED, "The app is closing.")));
        };
        cx.background_executor().spawn(async move {
            let sent = reach.rt.clone().spawn(async move {
                let to = reach.to(&r.node)?;
                let headers: Vec<(&str, &str)> = r
                    .headers
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.as_str()))
                    .collect();
                let body = r.body.as_ref().map(|(t, b)| (t.as_str(), b.as_slice()));
                let sent = http::send(&to.base, r.method, &r.path, &headers, body, r.within).await;
                sent.map_err(|e| to.no_answer(e))
            });
            let sent = (sent.await).map_err(|e| Error::new(UNREACHABLE, e.to_string()))?;
            sent.map(|(status, body)| Answer { status, body })
        })
    }

    /// The nodes as they are reached now, to read from off the app's
    /// thread (a web view's requests): `None` once the app is closing.
    pub fn reach(&self, cx: &App) -> Option<Reach> {
        self.read(cx, |h| Reach {
            nodes: (h.fleet.clients().iter())
                .map(|c| {
                    let (id, base) = (c.node(), c.base.clone());
                    let name = crate::settings::label(&h.settings.nodes, &id);
                    Reached {
                        name: if name.is_empty() { base.clone() } else { name },
                        is_offline: c.is_offline(),
                        id,
                        base,
                    }
                })
                .collect(),
            rt: h.fleet.here().runtime().clone(),
        })
    }

    /// [`Host::call`] for a command that changes something: without an
    /// answer it may have been done, which a read needs not say. The host
    /// cannot tell the two apart, so the caller does by which it asks.
    pub fn change<C: TypedCommand>(
        &self,
        node: NodeId,
        input: C,
        cx: &mut App,
    ) -> Task<Result<C::Output, NotConfirmed>> {
        let asked = self.call(node, input, cx);
        cx.background_executor()
            .spawn(async move { asked.await.map_err(NotConfirmed::from) })
    }

    /// Runs the node's typed command and reads its typed result. One that
    /// changes something goes through [`Host::change`].
    pub fn call<C: TypedCommand>(
        &self,
        node: NodeId,
        input: C,
        cx: &mut App,
    ) -> Task<Result<C::Output, Error>> {
        let body = match serde_json::to_vec(&input) {
            Ok(body) => body,
            Err(error) => {
                return Task::ready(Err(Error::new("invalid_argument", error.to_string())));
            }
        };
        let mut request = Request::new("POST", node, format!("/api/call/{}", C::NAME));
        request.body = Some(("application/json".into(), body));
        if let Some(within) = C::TIMEOUT {
            request = request.within(within);
        }
        let answer = self.request(request, cx);
        cx.background_executor().spawn(async move {
            let answer = answer.await?;
            if answer.ok() {
                return serde_json::from_slice(&answer.body).map_err(|error| {
                    Error::new(
                        INVALID_RESPONSE,
                        format!("The node's {} answer did not read: {error}", C::NAME),
                    )
                });
            }
            #[derive(serde::Deserialize)]
            struct Failure {
                error: Error,
            }
            Err(serde_json::from_slice::<Failure>(&answer.body)
                .map(|failure| failure.error)
                .unwrap_or_else(|_| Error::new(INVALID_RESPONSE, answer.error_text())))
        })
    }

    /// Sends a frame to one node. False when it is not reached now.
    pub fn send(&self, node: &NodeId, frame: Vec<u8>, cx: &App) -> bool {
        self.read(cx, |h| h.fleet.send(node.as_str(), frame))
            .unwrap_or(false)
    }

    /// The state of the link to `node`; `None` when the app follows no
    /// such node (it went from the fleet, or was never in it).
    pub fn link(&self, node: &NodeId, cx: &App) -> Option<LinkState> {
        self.read(cx, |h| h.link(node.as_str())).flatten()
    }

    /// Why `node` closed `area` as it started, if it did: it then sends none
    /// of the area's frames, so a page says this and not that it is reading.
    pub fn closed(&self, node: &NodeId, area: &str, cx: &App) -> Option<String> {
        let of = |h: &Hub| {
            let hello = h.fleet.get(node.as_str())?.hello.as_ref()?;
            let closed = hello.closed.iter().find(|closed| closed.area == area)?;
            Some(closed.to_string())
        };
        self.read(cx, of).flatten()
    }

    /// No node answers: every link went or was refused, as the top bar's
    /// offline words say. A page with nothing read yet says
    /// so rather than that it is reading.
    pub fn offline(&self, cx: &App) -> bool {
        self.read(cx, |h| {
            (h.fleet.clients().iter())
                .all(|c| matches!(c.state, LinkState::Lost | LinkState::Refused))
        })
        .unwrap_or(false)
    }

    /// The nodes followed as last seen, by id, also while they are away.
    pub fn known_nodes(&self, cx: &App) -> BTreeMap<String, KnownNode> {
        self.read(cx, Hub::known_nodes).unwrap_or_default()
    }

    /// Hands every frame of this page's kinds, from every node, to `tap`
    /// on the network thread first, from now on (see [`Tap`]). Frames of
    /// other kinds never reach it.
    pub fn tap(&self, tap: Tap, cx: &App) {
        let kinds = self.kinds;
        let mine: Tap =
            Arc::new(move |node, kind, body| owns(kinds, kind) && tap(node, kind, body));
        self.read(cx, |h| h.fleet.tap(mine));
    }

    /// Turns a channel on or off on every node, and on each node that comes
    /// into reach while it is on.
    pub fn channel(&self, kind: u8, on: bool, cx: &mut App) {
        self.update(cx, |h, _| h.fleet.channel(kind, on));
    }

    /// Says something on the status line.
    pub fn report(&self, status: Status, cx: &mut App) {
        self.update_frame(cx, |f, cx| f.report(status, cx));
    }

    /// Takes back what was said on the status line `at` (its `Status::at`),
    /// once it is no longer true; anything said since stays.
    pub fn withdraw(&self, at: SystemTime, cx: &mut App) {
        self.update_frame(cx, |f, cx| f.withdraw(at, cx));
    }

    /// When what the status line shows now was said (its `Status::at`).
    pub fn said_at(&self, cx: &App) -> Option<SystemTime> {
        self.read_frame(cx, |f| f.status_shown().map(|s| s.at))?
    }

    /// A moment's word in the status line.
    pub fn toast(&self, text: &str, cx: &mut App) {
        self.update_frame(cx, |f, cx| f.toast(text, cx));
    }

    /// Says a surface's new size, and how to put it back
    /// ([`AppFrame::zoomed`]).
    pub fn zoomed(&self, text: &str, reset: Option<crate::chords::Run>, cx: &mut App) {
        self.update_frame(cx, |f, cx| f.zoomed(text, reset, cx));
    }

    /// Opens `popup` over the others; the shell places it, closes it and
    /// gives the keyboard back ([`crate::popup`]).
    /// A page not shown waits to show it ([`AppFrame::open_parked`]),
    /// unless what it lent stands in the panel, where it may be opened from.
    pub fn popup(&self, popup: Popup, cx: &mut App) -> Option<PopupId> {
        let page = self.page;
        let lends = self.read(cx, |h| h.lends(page)).unwrap_or(false);
        self.update_frame(cx, |f, cx| {
            if f.is_parked(page) && !lends {
                f.open_parked(page, popup)
            } else {
                f.open_popup(page, popup, cx)
            }
        })
    }

    /// Closes popup `id`, running its dismiss, and whatever opened above
    /// it; nothing when it is already closed.
    pub fn close_popup(&self, id: PopupId, cx: &mut App) {
        self.update_frame(cx, |f, cx| f.close_popup(id, cx));
    }

    /// What a press that opens a menu does ([`crate::popup::OpensPopup`]):
    /// the press goes no further, `rows` are made from `page` as it is
    /// then, and a menu with any opens against what was pressed.
    pub fn menu_from<T: 'static>(
        &self,
        page: WeakEntity<T>,
        rows: impl Fn(&mut T, Spot, &mut Context<T>) -> Vec<MenuRow> + 'static,
    ) -> impl Fn(Spot, &mut Window, &mut App) + 'static {
        let host = self.clone();
        move |spot, _, cx| {
            cx.stop_propagation();
            let Ok(rows) = page.update(cx, |p, cx| rows(p, spot, cx)) else {
                return;
            };
            if !rows.is_empty() {
                host.menu_on(rows, spot, cx);
            }
        }
    }

    /// Opens a menu on what it came from ([`crate::popup::OpensPopup`]):
    /// that thing outlined, the menu flush against it.
    pub fn menu_on(&self, rows: Vec<MenuRow>, spot: Spot, cx: &mut App) {
        self.popup(Popup::menu(spot, Menu::new(rows)), cx);
    }

    /// Opens a menu at `spot` with its danger row `armed` already: a key
    /// that asked for the danger opens it one confirmation away.
    pub fn menu_armed(&self, rows: Vec<MenuRow>, spot: Spot, armed: usize, cx: &mut App) {
        let menu = Menu::new(rows).armed(armed);
        self.popup(Popup::menu(spot, menu), cx);
    }

    /// Opens a menu at `spot` for the keyboard: its first row it can pick
    /// is chosen, so Enter runs it and the arrows move on.
    pub fn menu_keyed(&self, rows: Vec<MenuRow>, spot: Spot, cx: &mut App) {
        self.popup(Popup::menu(spot, Menu::new(rows).keyed()), cx);
    }

    /// Asks before `row` runs, beside `spot`: its one row, a danger armed
    /// already, runs on a click or Enter; Escape or a press outside lets
    /// it go. Its hint says what is lost.
    pub fn confirm(&self, spot: Spot, row: MenuRow, cx: &mut App) -> Option<PopupId> {
        self.popup(
            Popup::menu(spot, Menu::new(vec![row.danger()]).armed(0)),
            cx,
        )
    }

    /// Opens this page's layer `layer.name` over the others; one of that
    /// name already open moves to the top.
    pub fn layer(&self, mut layer: Layer, cx: &mut App) {
        layer.name = self.layer_name(&layer.name);
        self.update_frame(cx, |f, cx| f.open(Surface::Layer(layer), cx));
    }

    /// Closes this page's layer `name` and whatever opened above it.
    pub fn close_layer(&self, name: &str, cx: &mut App) {
        let kind = self.layer_name(name);
        self.update_frame(cx, |f, cx| f.close(&kind, cx));
    }

    pub fn is_open(&self, name: &str, cx: &App) -> bool {
        let kind = self.layer_name(name);
        self.read_frame(cx, |f| f.stack.is_open(&kind))
            .unwrap_or(false)
    }

    /// Something this page opened, other than a menu, is on the stack.
    pub fn has_open(&self, cx: &App) -> bool {
        let prefix = format!("{}/", self.page);
        self.read_frame(cx, |f| f.has_open(&prefix))
            .unwrap_or(false)
    }

    /// Nothing is on the stack: no popup, menu or layer of any page.
    pub fn nothing_open(&self, cx: &App) -> bool {
        self.read_frame(cx, |f| f.stack.is_empty()).unwrap_or(true)
    }

    /// Popup `id` is open and nothing, not even a menu, opened over it.
    pub fn is_popup_top(&self, id: PopupId, cx: &App) -> bool {
        self.read_frame(
            cx,
            |f| matches!(f.stack.top(), Some(Surface::Popup(p)) if p.id() == id),
        )
        .unwrap_or(false)
    }

    /// This page's layer `name` is on top of the stack: nothing, not even
    /// a menu, opened over it.
    pub fn is_top(&self, name: &str, cx: &App) -> bool {
        let kind = self.layer_name(name);
        self.read_frame(cx, |f| {
            f.stack
                .top()
                .is_some_and(|s| crate::layers::Layer::kind(s) == kind)
        })
        .unwrap_or(false)
    }

    fn layer_name(&self, name: &str) -> String {
        format!("{}/{name}", self.page)
    }

    /// This page's settings: their defaults while it has none.
    pub fn setting<T: DeserializeOwned + Default>(&self, cx: &App) -> Result<T, Error> {
        self.read(cx, |h| h.settings.section(self.page))
            .unwrap_or_else(|| Ok(T::default()))
    }

    /// Keeps this page's settings.
    pub fn set_setting<T: Serialize>(&self, value: &T, cx: &mut App) -> Result<(), Error> {
        let page = self.page;
        self.update(cx, |h, cx| {
            h.settings.set_section(page, value)?;
            h.save(cx);
            Ok(())
        })
        .unwrap_or(Ok(()))
    }

    /// Hands `ask` to the page that answers it. When none does, the status
    /// line says so and so does the error.
    pub fn ask(&self, ask: Ask, cx: &mut App) -> Result<(), Error> {
        let from = self.page;
        self.update(cx, |h, cx| h.ask(from, ask, cx))
            .unwrap_or_else(|| Err(Error::new(CLOSED, "The app is closing.")))
    }

    /// Guards `view` (this page, or its content in the panel)
    /// against the window closing over its unsaved work: while
    /// `view` lives, closing the window asks `unsaved`, which names what it
    /// holds unsaved (a file's name) or is `None` when all is saved. While
    /// any guarded view names something, the window stays open until the
    /// user chooses to leave.
    pub fn guard_close<T: 'static>(
        &self,
        view: &Entity<T>,
        unsaved: impl Fn(&T, &App) -> Option<String> + 'static,
        cx: &mut App,
    ) {
        let page = self.page;
        let weak = view.downgrade();
        let any = weak.clone().into();
        let unsaved = Rc::new(move |cx: &App| weak.upgrade().and_then(|v| unsaved(v.read(cx), cx)));
        self.update(cx, |h, _| h.guard_close(page, any, unsaved));
    }

    /// The read model of type `T` pages share: one page publishes it, any
    /// page reads and observes it, built in any order. `None` only while
    /// the app closes.
    pub fn model<T: Default + 'static>(&self, cx: &mut App) -> Option<Entity<T>> {
        self.update(cx, |h, cx| h.model::<T>(cx))
    }

    /// Publishes `value` as the read model `T`, for every page that reads
    /// it; refused when another page publishes `T`.
    /// Readers hear only a value that differs from the last.
    pub fn publish<T: Default + PartialEq + 'static>(
        &self,
        value: T,
        cx: &mut App,
    ) -> Result<(), Error> {
        let page = self.page;
        let model = self
            .update(cx, |h, cx| h.publisher::<T>(page, cx))
            .unwrap_or_else(|| Err(Error::new(CLOSED, "The app is closing.")))?;
        model.update(cx, |m, cx| {
            if *m != value {
                *m = value;
                cx.notify();
            }
        });
        Ok(())
    }

    /// Posts a desktop notification; a click on it runs `click` in the
    /// window it came from. A later one with the same tag replaces it.
    pub fn notify(
        &self,
        notification: SystemNotification,
        click: impl Fn(&mut gpui::Window, &mut App) + 'static,
        cx: &mut App,
    ) {
        self.update(cx, |h, cx| h.notify(notification, Rc::new(click), cx));
    }

    /// Puts `view` in the side panel as this page's section: the column at
    /// the window's left, drawn in the pages' order on the pages `on` says.
    /// While the side panel is open this page's channels stay on, as while
    /// its content shows in the panel.
    pub fn lend_side(&self, view: AnyView, on: crate::hub::SideOn, cx: &mut App) {
        let page = self.page;
        assert!(
            !page.is_empty(),
            "a side section is lent by a page's own host"
        );
        self.update(cx, |h, cx| h.set_side(page, Some((view, on)), cx));
    }

    /// Whether the side panel is open.
    pub fn side_open(&self, cx: &App) -> bool {
        self.read(cx, |h| h.settings.side_open).unwrap_or(true)
    }

    /// Opens or puts away the side panel, kept for the next run.
    pub fn set_side_open(&self, open: bool, cx: &mut App) {
        self.update(cx, |h, cx| h.set_side_open(open, cx));
    }

    /// Shows `panel` in a tab of the panel at the window's edge, as this
    /// page's content of that name; what is open there already keeps its
    /// tab. The page shown makes room for it. While it shows, this page's
    /// channels stay on.
    pub fn show_panel(&self, panel: crate::panel::Panel, cx: &mut App) {
        let panel = self.own_panel(panel);
        self.update(cx, |h, cx| h.show_panel(panel, cx));
    }

    /// [`Self::show_panel`] for what a command opened, not the user: only
    /// the user opens the panel, as that narrows the terminals. A hidden one
    /// stays hidden, and its name shows that a new tab waits in it; what is
    /// there for one act waits by [`Self::hold_panel`].
    /// Whether the content shows now.
    pub fn offer_panel(&self, panel: crate::panel::Panel, cx: &mut App) -> bool {
        let name = panel.name.clone();
        let panel = self.own_panel(panel);
        self.update(cx, |h, cx| h.offer_panel(panel, cx));
        self.panel_shows(&name, cx)
    }

    fn own_panel(&self, mut panel: crate::panel::Panel) -> crate::panel::Panel {
        assert!(!self.page.is_empty(), "panel content is a page's own");
        panel.page = self.page;
        panel.name = self.layer_name(&panel.name);
        panel
    }

    /// Brings the tab of this page's content `name` forward, and the panel
    /// with it, if it is open.
    pub fn select_panel(&self, name: &str, cx: &mut App) {
        let name = self.layer_name(name);
        self.update(cx, |h, cx| h.select_panel(&name, cx));
    }

    /// [`Self::select_panel`] for what is opened anew, such as by a click on
    /// its name: it shows in another part of the panel than the one it is
    /// opened from, which stays in view.
    pub fn bring_panel(&self, name: &str, cx: &mut App) {
        let name = self.layer_name(name);
        self.update(cx, |h, cx| h.bring_panel(&name, cx));
    }

    /// Keeps the tab of this page's content `name`, as one written on is:
    /// the next one merely clicked opens beside it.
    pub fn keep_panel(&self, name: &str, cx: &mut App) {
        let name = self.layer_name(name);
        self.update(cx, |h, cx| h.keep_panel(&name, cx));
    }

    /// This page's content `name` turned out to be the same thing as its
    /// content `to`: each tab of it is `to`'s, or goes where `to` has one.
    pub fn panel_gives_way(&self, name: &str, to: &str, cx: &mut App) {
        let (name, to) = (self.layer_name(name), self.layer_name(to));
        self.update(cx, |h, cx| h.panel_gives_way(&name, &to, cx));
    }

    /// Closes the tab of this page's content `name`, in each of the user's
    /// panels that has one: the tab shown before it shows, or the panel
    /// hides when none is left.
    pub fn close_panel(&self, name: &str, cx: &mut App) {
        let name = self.layer_name(name);
        self.update(cx, |h, cx| h.remove_panel(&name, cx));
    }

    /// This page's content `name` stands in columns while `wide`: the panel
    /// takes its wide width while it shows.
    pub fn set_panel_wide(&self, name: &str, wide: bool, cx: &mut App) {
        let name = self.layer_name(name);
        self.update(cx, |h, cx| h.set_panel_wide(&name, wide, cx));
    }

    /// Hides the panel, its tabs kept, as a press on its name does: a
    /// relay's card with unsaved work keeps it shown.
    pub fn put_panel_away(&self, cx: &mut App) {
        self.update(cx, |_, cx| cx.emit(crate::hub::HubEvent::HidePanel));
    }

    /// Whether a web view should reserve its panel shortcut.
    pub fn shortcuts_on(&self, cx: &App) -> bool {
        self.read(cx, |h| h.settings.keys).unwrap_or(false)
    }

    /// This page's contents that have a tab since a restart and were not
    /// shown yet, each by the name its page opens it again by
    /// ([`crate::panel::Kept::name`]).
    pub fn waiting_panels(&self, cx: &App) -> Vec<String> {
        let names = |h: &crate::hub::Hub| {
            let parts = h.panels.all().iter().flat_map(|p| p.parts().parts());
            let mine = parts
                .flat_map(|part| part.contents())
                .filter(|c| c.page == self.page);
            mine.filter_map(|c| Some(c.waiting.as_ref()?.read(cx).tab.name.clone()))
                .collect()
        };
        self.read(cx, names).unwrap_or_default()
    }

    /// `panel`, there for one act, waits for the user until
    /// [`Self::let_go_panel`]: whenever it is out of view the panel's name
    /// says so, and a press there shows it.
    pub fn hold_panel(&self, panel: crate::panel::Panel, cx: &mut App) {
        let panel = self.own_panel(panel);
        self.update(cx, |h, cx| h.hold_panel(panel, cx));
    }

    pub fn let_go_panel(&self, name: &str, cx: &mut App) {
        let name = self.layer_name(name);
        self.update(cx, |h, cx| h.let_go_panel(&name, cx));
    }

    /// This page's content `name` waits by [`Self::hold_panel`].
    pub fn holds_panel(&self, name: &str, cx: &App) -> bool {
        let name = self.layer_name(name);
        self.read(cx, |h| h.holds_panel(&name)).unwrap_or(false)
    }

    /// This page's content `name` shows in the open panel.
    pub fn panel_shows(&self, name: &str, cx: &App) -> bool {
        let name = self.layer_name(name);
        self.read(cx, |h| {
            h.panel().shows(&name, h.shown().unwrap_or_default())
        })
        .unwrap_or(false)
    }

    /// The tab of this page's content `name` shows in the panel with the
    /// keyboard in it: its key then hides the panel, and brings the content
    /// forward otherwise. A keyboard in what stands under the tabs (Send)
    /// is not in the tab.
    pub fn panel_has_keys(&self, name: &str, window: &gpui::Window, cx: &App) -> bool {
        let tab = self.layer_name(name);
        let has_keys = |h: &crate::hub::Hub| match h.focused_part(window, cx) {
            Some(part) => h.panel().holding(&tab) == Some(part),
            // On the panel itself, it is in the tab last used.
            None => {
                let last = h.panel().last_shown_on(h.shown().unwrap_or_default());
                h.panel_focus.is_focused(window) && last.is_some_and(|p| p.name == tab)
            }
        };
        self.panel_shows(name, cx) && self.read(cx, has_keys).unwrap_or(false)
    }

    /// The panel's width.
    pub fn panel_width(&self, cx: &App) -> f32 {
        self.read(cx, |h| h.settings.panel_width)
            .unwrap_or(crate::theme::size::PANEL)
    }

    /// What the window shows now: its page, panel and open surfaces,
    /// the app's and node's builds, and its size.
    pub fn window_state(&self, window: &gpui::Window, cx: &App) -> WindowState {
        let size = window.viewport_size();
        let surfaces = self
            .read_frame(cx, |f| {
                f.stack
                    .iter()
                    .map(|s| crate::layers::Layer::kind(s).to_string())
                    .collect()
            })
            .unwrap_or_default();
        let mut state = self
            .read(cx, |h| {
                let here = h.fleet.here();
                let hello = here.hello.as_ref();
                WindowState {
                    app_build: h.build,
                    node_id: hello.map(|h| h.node.clone()).unwrap_or_default(),
                    node_url: here.base.clone(),
                    node_build: hello.map(|h| h.version.clone()).unwrap_or_default(),
                    page: h.shown(),
                    panel: h
                        .panel_on(h.shown().unwrap_or_default())
                        .map(|p| p.name.clone())
                        .collect(),
                    panel_is_open: h.panel_is_open(),
                    side_is_open: h.settings.side_open,
                    ..WindowState::default()
                }
            })
            .unwrap_or_default();
        state.surfaces = surfaces;
        state.width = f32::from(size.width);
        state.height = f32::from(size.height);
        state.scale = window.scale_factor();
        state
    }

    /// The window's pixels as it shows now ([`crate::capture`]).
    pub fn capture(
        &self,
        window: &gpui::Window,
        cx: &App,
    ) -> Result<crate::capture::Picture, Error> {
        let capture = self.read(cx, |h| h.capture).unwrap_or(crate::capture::none);
        capture(window)
    }

    /// The monitor under the pointer as it shows now, with its windows.
    pub fn capture_screen(&self, cx: &App) -> Result<crate::capture::Screen, Error> {
        let capture = self
            .read(cx, |h| h.capture_screen)
            .unwrap_or(crate::capture::no_screen);
        capture(cx)
    }

    /// The page the window shows.
    pub fn shown_page(&self, cx: &App) -> Option<&'static str> {
        self.read(cx, |h| h.shown()).flatten()
    }

    /// The width the side panel and the open panel take from the window
    /// while this page shows: what is left is the page's.
    pub fn side_room(&self, cx: &App) -> f32 {
        let page = self.page;
        self.read(cx, |h| {
            let side = h.side_room();
            side + h.panel_room(page).unwrap_or(0.)
        })
        .unwrap_or(crate::theme::size::SIDE)
    }

    /// How wide the page is: the window without [`Host::side_room`].
    pub fn room(&self, window: &Window, cx: &App) -> f32 {
        f32::from(window.viewport_size().width) - self.side_room(cx)
    }

    /// `frame` as the page's column `column`, sized by its edge.
    pub fn column(
        &self,
        column: Column,
        frame: gpui::Div,
        window: &mut Window,
        cx: &mut App,
    ) -> gpui::Div {
        match self.hub.upgrade() {
            Some(hub) => {
                let room = self.room(window, cx);
                column.sized(frame, room, &hub, window, cx)
            }
            None => frame,
        }
    }

    /// How wide the page's column `column` is now.
    pub fn column_width(&self, column: Column, window: &Window, cx: &App) -> f32 {
        let room = self.room(window, cx);
        self.read(cx, |hub| column.width(hub, room))
            .unwrap_or(column.first)
    }

    /// What commands asked to show on this page while the user typed.
    pub fn offers(&self, cx: &App) -> Vec<Ask> {
        self.read(cx, |h| {
            let offers = h.offers().of(self.page);
            offers.filter_map(|o| o.reveal.clone()).collect()
        })
        .unwrap_or_default()
    }

    /// `ask`, a command's, waits on this page's name for the user.
    pub fn offer(&self, ask: Ask, cx: &mut App) {
        let (page, reveal) = (self.page, Some(ask));
        self.update(cx, |h, cx| h.offer(Offer { page, reveal }, cx));
    }

    /// The first of [`Self::offers`], for the user who presses the page's
    /// name.
    pub fn take_offer(&self, cx: &mut App) -> Option<Ask> {
        let page = self.page;
        self.update(cx, |h, cx| h.take_offer(page, cx))
            .flatten()?
            .reveal
    }

    /// The user sees what `ask` would show.
    pub fn forget_offer(&self, ask: Ask, cx: &mut App) {
        let (page, reveal) = (self.page, Some(ask));
        self.update(cx, |h, cx| h.forget_offer(&Offer { page, reveal }, cx));
    }

    /// Shows this page.
    pub fn show(&self, cx: &mut App) {
        let page = self.page;
        self.update(cx, |_, cx| cx.emit(HubEvent::Show(page)));
    }
}
