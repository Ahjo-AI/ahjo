//! Pages plug into the shell through `Page` and `Host` alone: two toy
//! pages, made here, each reach the node, the status line, menus, layers,
//! chords and each other through their Host (asks, an answer in the panel
//! beside the asker, a read model, a page's content in the panel keeping its
//! channel on), against a fake node
//! this test starts. A third,
//! whose area every node turned off, has no tab; a fourth never has one.

use ahjo_app_kit::chords::Chord;
use ahjo_app_kit::declared::{Cell, Column};
use ahjo_app_kit::frame::Layer;
use ahjo_app_kit::host::Request;
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::link::socket::Tap;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::panel::Kept;
use ahjo_app_kit::popup::{OpensPopupOnClick, Outside, Popup, Spot};
use ahjo_app_kit::theme::size;
use ahjo_app_kit::{Answers, Ask, Build, Host, Mounted, Page, Setting, mount};
use ahjo_app_shell::Shell;
use ahjo_core::NodeId;
use ahjo_testkit::app::until;
use futures_util::{SinkExt, StreamExt};
use gpui::{
    Entity, Modifiers, TestAppContext, VisualTestContext, WeakEntity, Window, div, point,
    prelude::*, px,
};
use std::cell::RefCell;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio_tungstenite::tungstenite::Message;

const TOY: u8 = 0xc0;
/// Beta's kind.
const BETA_KIND: u8 = 0xc1;

/// A read model Alpha publishes: how many toy frames it heard.
#[derive(Default, PartialEq)]
struct Heard(usize);

thread_local! {
    static ALPHA: RefCell<Option<Entity<Alpha>>> = const { RefCell::new(None) };
    static BETA: RefCell<Option<Entity<Beta>>> = const { RefCell::new(None) };
}

struct Alpha {
    host: Host,
    me: WeakEntity<Alpha>,
    heard: Vec<String>,
    /// The kinds its tap was handed.
    tapped: Arc<Mutex<Vec<u8>>>,
    answer: Option<String>,
    revealed: Option<String>,
    chord: usize,
    row: usize,
    dismissed: bool,
    /// Its section as last read when a setting changed.
    settings: Option<serde_json::Value>,
    /// How many times it heard a setting change.
    changed: usize,
    /// The page's keyboard: a click on it takes the keys.
    focus: gpui::FocusHandle,
    /// The contents it was asked to open again after a restart.
    reopened: Vec<String>,
}

impl Alpha {
    fn build(host: Host, window: &mut Window, cx: &mut gpui::App) -> Mounted {
        mount(host, window, cx, |host, _, cx| {
            ALPHA.with(|a| *a.borrow_mut() = Some(cx.entity()));
            let tapped = Arc::new(Mutex::new(vec![]));
            let seen = tapped.clone();
            let tap: Tap = Arc::new(move |_, kind, _| {
                seen.lock().expect("tapped").push(kind);
                false
            });
            host.tap(tap, cx);
            Alpha {
                host,
                me: cx.entity().downgrade(),
                heard: vec![],
                tapped,
                answer: None,
                revealed: None,
                chord: 0,
                row: 0,
                dismissed: false,
                settings: None,
                changed: 0,
                focus: cx.focus_handle(),
                reopened: vec![],
            }
        })
    }
}

impl Page for Alpha {
    const ID: &'static str = "toy-a";
    const TITLE: &'static str = "Alpha";
    const KINDS: ahjo_core::frame::Kinds = &[TOY..=TOY];
    const CHANNELS: &'static [u8] = &[TOY];
    const ANSWERS: &'static [Answers] = &[Answers::Reveal("toy")];
    fn focus(&self, _: &gpui::App) -> Option<gpui::FocusHandle> {
        Some(self.focus.clone())
    }
    const SETTINGS: &'static [Setting] = &[
        Setting::toggle("loud", "Loud", false),
        Setting::number("size", "Size", 1., (1., 3., 1.)),
        Setting::text("folder", "Folder", "").note("Folder for downloads."),
        Setting::table(
            "rates",
            "Rates",
            &[
                Column {
                    key: "name",
                    label: "Name",
                    cell: Cell::Text,
                },
                Column {
                    key: "from",
                    label: "From",
                    cell: Cell::Date,
                },
                Column {
                    key: "rate",
                    label: "Rate",
                    cell: Cell::Number,
                },
            ],
        ),
    ];

    fn settings_changed(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.settings = Some(self.host.setting(cx).expect("its section reads"));
        self.changed += 1;
    }

    fn reopen(&mut self, content: &Kept, _: &mut Window, cx: &mut Context<Self>) {
        let name = content.name.as_str();
        self.reopened.push(name.to_owned());
        if name == "refused" {
            return;
        }
        let note = cx.new(|cx| {
            let mut note = Note::new(name.to_owned().leak(), cx);
            note.kept = Some(content.clone());
            note
        });
        let content = ahjo_app_kit::panel::Panel::new(name, note);
        self.host.show_panel(content, cx);
    }

    fn frame(&mut self, node: &NodeId, _: u8, body: &[u8], _: &mut Window, cx: &mut Context<Self>) {
        self.heard
            .push(format!("{node}:{}", String::from_utf8_lossy(body)));
        self.host
            .publish(Heard(self.heard.len()), cx)
            .expect("Alpha alone publishes Heard");
        cx.notify();
    }

    fn shown(&mut self, shown: bool, _: &mut Window, cx: &mut Context<Self>) {
        if !shown || self.answer.is_some() {
            return;
        }
        let asked = self
            .host
            .request(Request::get(NodeId::default(), "/toy"), cx);
        cx.spawn(async move |this, cx| {
            let got = asked.await;
            let _ = this.update(cx, |p, cx| {
                p.answer = Some(match got {
                    Ok(a) => format!("{} {}", a.status, String::from_utf8_lossy(&a.body)),
                    Err(e) => e.to_string(),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn answer(&mut self, ask: Ask, _: &'static str, _: &mut Window, cx: &mut Context<Self>) {
        if let Ask::Reveal { id, .. } = ask {
            self.revealed = Some(id);
        }
        cx.notify();
    }

    fn chords(&self, _: &gpui::App) -> Vec<Chord> {
        let me = self.me.clone();
        vec![
            Chord::new("Toy chord", move |_, cx| {
                let _ = me.update(cx, |p, cx| {
                    p.chord += 1;
                    cx.notify();
                });
            })
            .ctrl_shift("t"),
        ]
    }
}

/// Content of the window's panel: a note, which may hold an unsaved
/// edit that keeps the panel open.
struct Note {
    name: &'static str,
    focus: gpui::FocusHandle,
    /// It names no place for the keyboard, as an issue does not.
    no_keys: bool,
    unsaved: bool,
    is_closed: bool,
    /// It comes back after a restart by this.
    kept: Option<Kept>,
    asked: usize,
    /// Clicks on the page beside it that it heard.
    outside: usize,
}

impl Note {
    fn new(name: &'static str, cx: &mut Context<Self>) -> Self {
        Self {
            name,
            focus: cx.focus_handle(),
            no_keys: false,
            unsaved: false,
            is_closed: false,
            kept: None,
            asked: 0,
            outside: 0,
        }
    }
}

impl Render for Note {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let name = self.name;
        div()
            .debug_selector(move || name.into())
            .track_focus(&self.focus)
            .size_full()
            .child("A note")
    }
}

impl ahjo_app_kit::panel::PanelView for Note {
    fn label(&self, _: &gpui::App) -> gpui::SharedString {
        self.name.into()
    }
    fn kept(&self, _: &gpui::App) -> Option<Kept> {
        self.kept.clone()
    }
    fn head(&mut self, _: &mut Window, _: &mut Context<Self>) -> gpui::AnyElement {
        let name = self.name;
        div()
            .debug_selector(move || format!("{name}-head"))
            .child(name)
            .into_any_element()
    }
    fn may_close(&mut self, _: &mut Window, _: &mut Context<Self>) -> bool {
        self.asked += 1;
        !self.unsaved
    }
    fn closed(&mut self, _: &mut Context<Self>) {
        self.is_closed = true;
    }
    fn clicked_outside(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.outside += 1;
    }
    fn focus(&self, _: &gpui::App) -> Option<gpui::FocusHandle> {
        (!self.no_keys).then(|| self.focus.clone())
    }
}

impl Render for Alpha {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (menu_host, layer_host) = (self.host.clone(), self.host.clone());
        let open_host = self.host.clone();
        let (me, me2) = (self.me.clone(), self.me.clone());
        div()
            .debug_selector(|| "toy-a-page".into())
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .gap(px(10.))
            .child(
                div()
                    .id("toy-menu")
                    .debug_selector(|| "toy-menu".into())
                    .w(px(80.))
                    .h(px(30.))
                    .child("Menu")
                    .on_popup_click(move |spot, _, cx| {
                        let me = me.clone();
                        let row = MenuRow::new("Toy row", move |_, cx| {
                            let _ = me.update(cx, |p, cx| {
                                p.row += 1;
                                cx.notify();
                            });
                        });
                        menu_host.menu_on(vec![row], spot, cx);
                    }),
            )
            .child(
                div()
                    .id("toy-layer")
                    .debug_selector(|| "toy-layer".into())
                    .w(px(80.))
                    .h(px(30.))
                    .child("Layer")
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let me = me2.clone();
                        let layer =
                            Layer::new("note", cx.new(|cx| Note::new("toy-layer-note", cx)))
                                .on_dismiss(move |_, cx| {
                                    let _ = me.update(cx, |p, cx| {
                                        p.dismissed = true;
                                        cx.notify();
                                    });
                                });
                        layer_host.layer(layer, cx);
                    })),
            )
            .child(
                div()
                    .id("toy-open")
                    .debug_selector(|| "toy-open".into())
                    .w(px(80.))
                    .h(px(30.))
                    .child("Open beside")
                    .on_click(move |_, _, cx| {
                        let ask = Ask::OpenPath {
                            node: NodeId("toy-node".into()),
                            path: "/notes.txt".into(),
                            beside: true,
                        };
                        open_host.ask(ask, cx).expect("Beta answers it");
                    }),
            )
    }
}

struct Beta {
    host: Host,
    refused: Option<String>,
    frames: Vec<String>,
    /// Alpha's read model, as Beta sees it.
    heard: Entity<Heard>,
    /// What it was asked to open, and by whom.
    opened: Option<(String, &'static str)>,
}

impl Beta {
    fn build(host: Host, window: &mut Window, cx: &mut gpui::App) -> Mounted {
        mount(host, window, cx, |host, _, cx| {
            BETA.with(|b| *b.borrow_mut() = Some(cx.entity()));
            // Read before Alpha publishes: built in any order.
            let heard = host.model::<Heard>(cx).expect("the hub");
            cx.observe(&heard, |_, _, cx| cx.notify()).detach();
            Beta {
                host,
                refused: None,
                frames: vec![],
                heard,
                opened: None,
            }
        })
    }
}

impl Page for Beta {
    const ID: &'static str = "toy-b";
    const TITLE: &'static str = "Beta";
    const KINDS: ahjo_core::frame::Kinds = &[BETA_KIND..=BETA_KIND];
    const ANSWERS: &'static [Answers] = &[Answers::OpenPath, Answers::Reveal("item")];

    fn frame(&mut self, _: &NodeId, _: u8, body: &[u8], _: &mut Window, cx: &mut Context<Self>) {
        self.frames.push(String::from_utf8_lossy(body).into());
        cx.notify();
    }

    /// Opens the path, or the item, in the panel beside the page that
    /// asked when it asks so, and on itself otherwise.
    fn answer(&mut self, ask: Ask, from: &'static str, _: &mut Window, cx: &mut Context<Self>) {
        let beside = ask.beside();
        let opened = match ask {
            Ask::OpenPath { path, .. } => path,
            Ask::Reveal { id, .. } => id,
            _ => return,
        };
        self.opened = Some((opened, from));
        if beside {
            let note = cx.new(|cx| Note::new("toy-beside", cx));
            self.host
                .show_panel(ahjo_app_kit::panel::Panel::new("note", note), cx);
        }
    }
}

impl Render for Beta {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let host = self.host.clone();
        div()
            .size_full()
            .flex()
            .child(
                div()
                    .id("toy-ask")
                    .debug_selector(|| "toy-ask".into())
                    .w(px(80.))
                    .h(px(30.))
                    .child("Ask")
                    .on_click(move |_, _, cx| {
                        let ask = Ask::Reveal {
                            what: "toy".into(),
                            id: "42".into(),
                            node: None,
                            part: None,
                            beside: false,
                        };
                        host.ask(ask, cx).expect("Alpha answers it");
                    }),
            )
            .child(
                div()
                    .id("toy-ask-none")
                    .debug_selector(|| "toy-ask-none".into())
                    .w(px(80.))
                    .h(px(30.))
                    .child("Ask nobody")
                    .on_click(cx.listener(|b, _, _, cx| {
                        let ask = Ask::Send {
                            reference: "x".into(),
                            target: None,
                        };
                        b.refused = b.host.ask(ask, cx).err().map(|e| e.code);
                        cx.notify();
                    })),
            )
    }
}

/// A page whose area every node has turned off.
struct Gamma;

impl Page for Gamma {
    const ID: &'static str = "toy-c";
    const TITLE: &'static str = "Gamma";
    const AREA: Option<&'static str> = Some("dark");
}

impl Render for Gamma {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn gamma(host: Host, window: &mut Window, cx: &mut gpui::App) -> Mounted {
    mount(host, window, cx, |_, _, _| Gamma)
}

/// A page without a tab: never shown, it lives by what it lends.
struct Delta;

impl Page for Delta {
    const ID: &'static str = "toy-d";
    const TITLE: &'static str = "Delta";
    const TAB: bool = false;
}

impl Render for Delta {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn delta(host: Host, window: &mut Window, cx: &mut gpui::App) -> Mounted {
    mount(host, window, cx, |_, _, _| Delta)
}

/// Delta first: the app opens on the first page that has a tab.
const PAGES: &[Build] = &[delta, Alpha::build, Beta::build, gamma];

/// A node of one environment: it says hello with area `dark` off, answers
/// `GET /toy`, and once the toy channel is on sends one toy frame. What
/// the app sends it is kept in `heard`.
fn fake_node(heard: Arc<Mutex<Vec<Vec<u8>>>>) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
    let address = listener.local_addr().expect("its address");
    listener.set_nonblocking(true).expect("nonblocking");
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).expect("listener");
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(serve(stream, heard.clone()));
            }
        });
    });
    format!("http://{address}")
}

async fn serve(mut stream: tokio::net::TcpStream, heard: Arc<Mutex<Vec<Vec<u8>>>>) {
    let mut head = [0u8; 64];
    let Ok(n) = stream.peek(&mut head).await else {
        return;
    };
    if !head[..n].starts_with(b"GET /ws") {
        let mut request = vec![0u8; 4096];
        let _ = stream.read(&mut request).await;
        let (status, body) = if head[..n].starts_with(b"GET /toy ") {
            ("200 OK", r#"{"word":"pong"}"#)
        } else {
            ("404 Not Found", r#"{"error":"no such route"}"#)
        };
        let answer = format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(answer.as_bytes()).await;
        return;
    }
    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
        return;
    };
    let hello = serde_json::json!({
        "node": "toy-node", "device": "rig", "environment": "test",
        "version": "0.0.1", "protocol": ahjo_core::PROTOCOL, "off": ["dark"],
    });
    let mut frame = vec![0x00];
    frame.extend_from_slice(hello.to_string().as_bytes());
    if ws.send(Message::Binary(frame.into())).await.is_err() {
        return;
    }
    while let Some(Ok(msg)) = ws.next().await {
        let Message::Binary(bytes) = msg else {
            continue;
        };
        heard.lock().expect("heard").push(bytes.to_vec());
        if bytes[..] == [TOY, 1] {
            let toy = [&[TOY][..], b"ping"].concat();
            let beta = [&[BETA_KIND][..], b"pong"].concat();
            for frame in [toy, beta] {
                if ws.send(Message::Binary(frame.into())).await.is_err() {
                    return;
                }
            }
        }
    }
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    cx.run_until_parked();
    let at = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"))
        .center();
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

fn settings_path(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("ahjo-app-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scratch folder");
    dir.join("app.json")
}

fn status(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
    shell.read_with(cx, |s, cx| {
        s.hub()
            .read(cx)
            .frame
            .read(cx)
            .status
            .as_ref()
            .map(|s| s.text.clone())
            .unwrap_or_default()
    })
}

fn hello_device(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
    shell.read_with(cx, |s, cx| {
        let hub = s.hub().read(cx);
        hub.fleet
            .here()
            .hello
            .as_ref()
            .map(|h| h.device.clone())
            .unwrap_or_default()
    })
}

fn alpha() -> Entity<Alpha> {
    ALPHA.with(|a| a.borrow().clone()).expect("Alpha was made")
}

#[gpui::test]
fn two_toy_pages_plug_in_through_their_host(cx: &mut TestAppContext) {
    let heard = Arc::new(Mutex::new(vec![]));
    let node = fake_node(heard.clone());
    let settings = settings_path("toy-pages");
    // The fake node and the link run on their own threads.
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let address = node.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });

    until(cx, "the link to open", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    // Connected as asked, the app says nothing; the node it reached is
    // the one the hello names.
    assert_eq!(status(&shell, cx), "");
    assert_eq!(hello_device(&shell, cx), "rig");

    // The tab bar: both toy pages, not the one whose area is off.
    cx.run_until_parked();
    assert!(cx.debug_bounds("tab-toy-a").is_some());
    assert!(cx.debug_bounds("tab-label-Alpha").is_some());
    assert!(cx.debug_bounds("tab-toy-b").is_some());
    assert!(cx.debug_bounds("tab-toy-c").is_none(), "its area is off");
    assert!(cx.debug_bounds("tab-toy-d").is_none(), "it has no tab");
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy-a"));
    let shown = shell.update_in(cx, |s, window, cx| s.show_id("toy-d", window, cx));
    assert!(!shown, "a page without a tab is never shown");
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy-a"));

    // Shown, Alpha turned its channel on, heard its frame and asked over HTTP.
    let a = alpha();
    until(cx, "the toy frame and the HTTP answer", |cx| {
        a.read_with(cx, |a, _| !a.heard.is_empty() && a.answer.is_some())
    });
    a.read_with(cx, |a, _| {
        assert_eq!(a.heard, ["toy-node:ping"]);
        assert_eq!(a.answer.as_deref(), Some(r#"200 {"word":"pong"}"#));
    });
    assert!(heard.lock().expect("heard").contains(&vec![TOY, 1]));

    // Alpha's tap saw its own kind only: not the hello, not Beta's frame,
    // which reached Beta.
    let b = BETA.with(|b| b.borrow().clone()).expect("Beta was made");
    until(cx, "Beta's frame", |cx| {
        b.read_with(cx, |b, _| !b.frames.is_empty())
    });
    assert_eq!(
        *a.read_with(cx, |a, _| a.tapped.clone()).lock().unwrap(),
        [TOY]
    );

    // Beta reads what Alpha publishes; no other page may publish it.
    assert_eq!(b.read_with(cx, |b, cx| b.heard.read(cx).0), 1);
    let refused = shell.update(cx, |s, cx| {
        let other = Host::new(s.hub()).for_page("toy-b", &[]);
        other.publish(Heard(9), cx).unwrap_err()
    });
    assert_eq!(refused.code, "published_twice");
    assert_eq!(b.read_with(cx, |b, cx| b.heard.read(cx).0), 1);

    // Its chord, by Ctrl+Shift and its letter; quietly, unless the user
    // asked to see the keys. Alt and the letter is the page's.
    cx.simulate_keystrokes("ctrl-shift-t");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("key-echo").is_none(),
        "no keys shown by default"
    );
    cx.simulate_keystrokes("alt-t ctrl-t");
    cx.run_until_parked();
    assert_eq!(a.read_with(cx, |a, _| a.chord), 1);
    cx.simulate_keystrokes("ctrl-shift-t");
    cx.run_until_parked();
    assert_eq!(a.read_with(cx, |a, _| a.chord), 2);
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |h, _| h.settings.show_keys = true)
    });
    cx.simulate_keystrokes("ctrl-shift-t");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("key-echo").is_some(),
        "the keys shown when asked"
    );
    assert_eq!(a.read_with(cx, |a, _| a.chord), 3);
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |h, _| h.settings.show_keys = false)
    });

    // Its menu row.
    click(cx, "toy-menu");
    click(cx, "menu-row-0");
    assert_eq!(a.read_with(cx, |a, _| a.row), 1);

    // Its layer, on the one stack: Escape closes it and runs its dismiss.
    click(cx, "toy-layer");
    assert!(shell.read_with(cx, |s, cx| {
        !s.hub().read(cx).frame.read(cx).stack.is_empty()
    }));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(a.read_with(cx, |a, _| a.dismissed));
    assert!(shell.read_with(cx, |s, cx| s.hub().read(cx).frame.read(cx).stack.is_empty()));

    // Opened beside Alpha by Beta, Alpha staying shown.
    click(cx, "toy-open");
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy-a"));
    assert_eq!(
        b.read_with(cx, |b, _| b.opened.clone()),
        Some(("/notes.txt".into(), "toy-a"))
    );
    assert!(
        cx.debug_bounds("toy-beside").is_some(),
        "drawn beside Alpha"
    );

    // Beta, by its tab; Alpha's channel goes off as it hides.
    click(cx, "tab-toy-b");
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy-b"));
    until(cx, "the channel to go off", |_| {
        heard.lock().expect("heard").contains(&vec![TOY, 0])
    });

    // Beta reaches Alpha only by asking; what nobody answers says so.
    click(cx, "toy-ask-none");
    assert_eq!(
        b.read_with(cx, |b, _| b.refused.clone()).as_deref(),
        Some(ahjo_core::unanswered::UNANSWERED)
    );
    assert_eq!(status(&shell, cx), "Nothing here can send to a session.");
    click(cx, "toy-ask");
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy-a"));
    assert_eq!(
        a.read_with(cx, |a, _| a.revealed.clone()).as_deref(),
        Some("42")
    );

    // The Settings page lists the shell's settings and what Alpha declares;
    // a change goes into Alpha's section, and Alpha hears it.
    click(cx, "tab-settings");
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("settings"));
    let node_field = cx
        .debug_bounds(Box::leak(
            format!("setting-app-node:{address}").into_boxed_str(),
        ))
        .unwrap();
    // Alpha's settings are its own group in the list.
    click(cx, "settings-group-toy-a");
    let folder_field = cx.debug_bounds("setting-toy-a-folder:").unwrap();
    assert!(folder_field.size.width >= gpui::px(300.));
    // The nodes' list takes the width; an address shares its row there.
    assert!(node_field.size.width >= gpui::px(160.));
    click(cx, "setting-toy-a-loud");
    click(cx, "setting-toy-a-size-up");
    assert_eq!(
        a.read_with(cx, |a, _| a.settings.clone()),
        Some(serde_json::json!({"loud": true, "size": 2.0}))
    );
    // A table's row starts today, is kept as its cells are typed, and a
    // cell its column does not take leaves what was kept and says so.
    let rates = |cx: &mut VisualTestContext| {
        a.read_with(cx, |a, _| a.settings.clone()).unwrap()["rates"].clone()
    };
    click(cx, "setting-toy-a-rates-add");
    cx.run_until_parked();
    let from = rates(cx)[0]["from"].as_str().unwrap().to_owned();
    assert_eq!(from.len(), "2026-12-25".len(), "{from}");
    cx.simulate_input("opus");
    cx.simulate_keystrokes("tab tab");
    cx.run_until_parked();
    cx.simulate_input("2.5");
    cx.run_until_parked();
    let kept = serde_json::json!([{"name": "opus", "from": from, "rate": 2.5}]);
    assert_eq!(rates(cx), kept);
    assert!(cx.debug_bounds("setting-table-refused").is_none());
    cx.simulate_input("x");
    cx.run_until_parked();
    assert_eq!(rates(cx), kept);
    assert!(cx.debug_bounds("setting-table-refused").is_some());
    // Another row added and taken away leaves the refused words and why.
    click(cx, "setting-toy-a-rates-add");
    cx.run_until_parked();
    assert_eq!(rates(cx).as_array().unwrap().len(), 2);
    assert!(cx.debug_bounds("setting-table-refused").is_some());
    click(cx, "setting-toy-a-rates-1-remove");
    cx.run_until_parked();
    assert_eq!(rates(cx), kept);
    assert!(cx.debug_bounds("setting-table-refused").is_some());
    click(cx, "setting-toy-a-rates-0-name");
    cx.simulate_keystrokes("tab tab end backspace");
    cx.run_until_parked();
    assert_eq!(rates(cx), kept);
    assert!(cx.debug_bounds("setting-table-refused").is_none());
    // A press is taken as the key is let go.
    let let_go = |cx: &mut VisualTestContext| {
        let keystroke = gpui::Keystroke::parse("enter").unwrap();
        cx.simulate_event(gpui::KeyUpEvent { keystroke });
        cx.run_until_parked();
    };
    // Tab goes on to the row's Remove, then Add, then out of the table;
    // Shift+Tab leaves it at the first cell.
    cx.simulate_keystrokes("tab tab enter");
    let_go(cx);
    assert_eq!(
        rates(cx).as_array().unwrap().len(),
        2,
        "Add, by the keyboard"
    );
    cx.simulate_keystrokes("tab tab tab enter");
    let_go(cx);
    assert_eq!(rates(cx), kept, "the new row's Remove");
    for way in ["tab tab tab tab tab", "shift-tab"] {
        click(cx, "setting-toy-a-rates-0-name");
        cx.simulate_keystrokes(way);
        cx.simulate_input("z");
        cx.run_until_parked();
        assert_eq!(rates(cx), kept, "{way} left the table");
        assert!(cx.debug_bounds("setting-table-refused").is_none(), "{way}");
        cx.simulate_keystrokes("backspace");
        cx.run_until_parked();
    }
    // In a narrow window a row takes more lines and hides none of its cells.
    let wide = cx.update(|window, _| window.viewport_size());
    cx.simulate_resize(gpui::size(px(1000.), px(800.)));
    cx.run_until_parked();
    let name = cx.debug_bounds("setting-toy-a-rates-0-name").unwrap();
    assert!(name.size.width >= px(160.), "{name:?}");
    let remove = cx.debug_bounds("setting-toy-a-rates-0-remove").unwrap();
    assert!(remove.right() <= px(1000.), "{remove:?}");
    cx.simulate_resize(wide);
    cx.run_until_parked();
    click(cx, "setting-toy-a-rates-0-remove");
    assert_eq!(rates(cx), serde_json::json!([]));
    click(cx, "settings-group-app");
    click(cx, "setting-app-keys");
    assert!(!shell.read_with(cx, |s, cx| s.hub().read(cx).settings.keys));

    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// How many times the app turned the toy channel `on` (or off).
fn toy_channel(heard: &Mutex<Vec<Vec<u8>>>, on: bool) -> usize {
    let frame = vec![TOY, on as u8];
    heard
        .lock()
        .expect("heard")
        .iter()
        .filter(|f| **f == frame)
        .count()
}

#[gpui::test]
fn a_pages_content_in_the_panel_keeps_its_channel_on(cx: &mut TestAppContext) {
    let heard = Arc::new(Mutex::new(vec![]));
    let node = fake_node(heard.clone());
    let settings = settings_path("lent");
    // The fake node and the link run on their own threads.
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    until(cx, "Alpha's channel on", |_| toy_channel(&heard, true) == 1);
    click(cx, "tab-toy-b");
    until(cx, "Alpha's channel off", |_| {
        toy_channel(&heard, false) == 1
    });

    // Alpha shows a note in the panel while Beta shows: Alpha's channel
    // comes on and brings its frames.
    let a = alpha();
    let before = a.read_with(cx, |a, _| a.heard.len());
    let alpha_host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    cx.update(|_, cx| {
        let note = cx.new(|cx| Note::new("alpha-note", cx));
        alpha_host.show_panel(ahjo_app_kit::panel::Panel::new("note", note), cx);
    });
    until(cx, "the lent view's channel and frame", |cx| {
        toy_channel(&heard, true) == 2 && a.read_with(cx, |a, _| a.heard.len()) > before
    });
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy-b"));
    assert!(cx.update(|_, cx| alpha_host.panel_shows("note", cx)));

    // Across page switches it stays, and its channel is never turned off.
    click(cx, "tab-toy-a");
    click(cx, "tab-toy-b");
    assert!(cx.update(|_, cx| alpha_host.panel_shows("note", cx)));
    assert_eq!(toy_channel(&heard, false), 1);
    assert_eq!(toy_channel(&heard, true), 2);

    // Taken out while Beta shows: gone, and the channel goes off.
    cx.update(|_, cx| alpha_host.close_panel("note", cx));
    until(cx, "the channel off", |_| toy_channel(&heard, false) == 2);
    assert!(!cx.update(|_, cx| alpha_host.panel_shows("note", cx)));
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// A side panel section, found by its name.
struct Section(&'static str);

impl Render for Section {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let name = self.0;
        div().debug_selector(move || name.into()).child(name)
    }
}

#[gpui::test]
fn a_section_lent_for_the_other_pages_gives_way_on_its_own(cx: &mut TestAppContext) {
    use ahjo_app_kit::hub::SideOn;
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("side-on");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    let host = |page| shell.read_with(cx, |s, _| Host::new(s.hub()).for_page(page, &[]));
    let (alpha_host, beta_host) = (host("toy-a"), host("toy-b"));
    cx.update(|_, cx| {
        alpha_host.lend_side(cx.new(|_| Section("side-a")).into(), SideOn::OtherPages, cx);
        beta_host.lend_side(cx.new(|_| Section("side-b")).into(), SideOn::EveryPage, cx);
    });
    cx.run_until_parked();
    let drawn = |cx: &mut VisualTestContext, name| cx.debug_bounds(name).is_some();
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy-a"));
    assert!(!drawn(cx, "side-a"), "Alpha shows the same thing itself");
    assert!(drawn(cx, "side-b"), "Beta's is on every page");
    click(cx, "tab-toy-b");
    assert!(drawn(cx, "side-a") && drawn(cx, "side-b"), "both on Beta");

    // Put away, its "›" opens it: pressed, or from the keyboard.
    let is_open = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, cx| s.hub().read(cx).settings.side_open)
    };
    let put_away = |cx: &mut VisualTestContext| {
        cx.update(|_, cx| beta_host.set_side_open(false, cx));
        cx.run_until_parked();
        assert!(!is_open(cx) && drawn(cx, "side-open"));
    };
    put_away(cx);
    click(cx, "side-open");
    assert!(is_open(cx), "a click");
    put_away(cx);
    cx.simulate_keystrokes("tab enter");
    let keystroke = gpui::Keystroke::parse("enter").expect("a key");
    cx.simulate_event(gpui::KeyUpEvent { keystroke });
    cx.run_until_parked();
    assert!(is_open(cx), "Enter on it");
    // The button is gone with the edge: the page shown has the keyboard.
    click(cx, "tab-toy-a");
    let on_page =
        |cx: &mut VisualTestContext| cx.update(|w, cx| alpha().read(cx).focus.is_focused(w));
    put_away(cx);
    cx.update(|window, cx| window.blur(cx));
    cx.simulate_keystrokes("tab enter");
    let keystroke = gpui::Keystroke::parse("enter").expect("a key");
    cx.simulate_event(gpui::KeyUpEvent { keystroke });
    cx.run_until_parked();
    assert!(is_open(cx) && on_page(cx), "after Enter");
    put_away(cx);
    click(cx, "side-open");
    assert!(is_open(cx) && on_page(cx), "after a click");
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

#[gpui::test]
fn content_for_its_own_page_stands_only_there_until_taken_out(cx: &mut TestAppContext) {
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("own-panel");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    let alpha = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    cx.update(|_, cx| {
        let note = cx.new(|cx| Note::new("panel-a", cx));
        alpha.show_panel(
            ahjo_app_kit::panel::Panel::new("card", note).on_its_page(),
            cx,
        );
    });
    cx.run_until_parked();
    let drawn = |cx: &mut VisualTestContext, name| cx.debug_bounds(name).is_some();
    assert!(drawn(cx, "panel-a"), "on Alpha, its own page");
    click(cx, "tab-toy-b");
    assert!(!drawn(cx, "panel-a"), "not on Beta");
    click(cx, "tab-toy-a");
    assert!(drawn(cx, "panel-a"), "back on Alpha");
    cx.update(|_, cx| alpha.close_panel("card", cx));
    cx.run_until_parked();
    assert!(!drawn(cx, "panel-a"), "taken out");
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

#[gpui::test]
fn with_no_pages_the_shell_connects_to_its_node(cx: &mut TestAppContext) {
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("no-pages");
    // The fake node and the link run on their own threads.
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[], Some(node), Some(path), window, cx)
    });
    until(cx, "the link to open", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    // Connected as asked, the app says nothing; the node it reached is
    // the one the hello names.
    assert_eq!(status(&shell, cx), "");
    assert_eq!(hello_device(&shell, cx), "rig");
    // Only the shell's own Settings page, from which the node is set.
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("settings"));
    assert!(cx.debug_bounds("tab-settings").is_some());
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// Long enough for the app's settings write to come due.
const SAVED: Duration = Duration::from_millis(300);

/// The settings file as it is now.
fn on_disk(path: &std::path::Path) -> Option<ahjo_app_kit::settings::Settings> {
    ahjo_app_kit::settings::Settings::parse(&std::fs::read_to_string(path).ok()?)
}

#[gpui::test]
fn an_agents_edit_to_app_json_reaches_the_page_and_the_apps_own_writes_do_not(
    cx: &mut TestAppContext,
) {
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("reload");
    // The fake node, the link and the file watcher run on their own threads.
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    let hub = shell.read_with(cx, |s, _| s.hub().clone());
    let in_app = |cx: &mut VisualTestContext| hub.read_with(cx, |h, _| h.settings.clone());
    // Connected, the app keeps the fleet it saw: once its write is due, the
    // file holds what the app does.
    until(cx, "the link to open", |cx| {
        hub.read_with(cx, |h, _| h.fleet.here().state == LinkState::Open)
    });
    cx.executor().advance_clock(SAVED);
    until(cx, "the app's first write", |cx| {
        on_disk(&settings) == Some(in_app(cx))
    });
    let a = alpha();
    assert_eq!(a.read_with(cx, |a, _| a.changed), 0);

    // An agent turns Alpha's toggle on in the file: Alpha hears it at once.
    let mut edited = in_app(cx);
    edited.set_value("toy-a", "loud", serde_json::json!(true));
    let at = Instant::now();
    std::fs::write(&settings, ahjo_app_kit::settings_file::text(&edited))
        .expect("the agent's edit");
    until(cx, "Alpha to hear the edit", |cx| {
        a.read_with(cx, |a, _| a.changed == 1)
    });
    assert!(at.elapsed() < Duration::from_secs(2), "{:?}", at.elapsed());
    assert_eq!(
        a.read_with(cx, |a, _| a.settings.clone()),
        Some(serde_json::json!({"loud": true}))
    );
    assert!(status(&shell, cx).starts_with("Settings read again from "));

    // A theme that does not exist is said by name, and stays said when
    // something else in the file changes (ahjo-k5ig).
    let known = edited.theme.clone();
    edited.theme = "no-such-theme".into();
    for loud in [false, true] {
        let heard = a.read_with(cx, |a, _| a.changed);
        edited.set_value("toy-a", "loud", serde_json::json!(loud));
        std::fs::write(&settings, ahjo_app_kit::settings_file::text(&edited)).unwrap();
        until(cx, "the edit heard", |cx| {
            a.read_with(cx, |a, _| a.changed > heard)
        });
        assert!(status(&shell, cx).contains("\"no-such-theme\""));
    }
    edited.theme = known;
    std::fs::write(&settings, ahjo_app_kit::settings_file::text(&edited)).unwrap();
    until(cx, "read again", |cx| {
        status(&shell, cx).starts_with("Settings read again from ")
    });
    a.update(cx, |a, _| a.changed = 1);

    // Turned off on the Settings page: one write, and Alpha hears it once.
    click(cx, "tab-settings");
    click(cx, "settings-group-toy-a");
    click(cx, "setting-toy-a-loud");
    assert_eq!(a.read_with(cx, |a, _| a.changed), 2);
    cx.executor().advance_clock(SAVED);
    until(cx, "the app's write", |_| {
        on_disk(&settings).and_then(|s| s.value("toy-a", "loud").cloned())
            == Some(serde_json::json!(false))
    });
    let written = std::fs::metadata(&settings)
        .and_then(|m| m.modified())
        .unwrap();
    // Time for the watcher to hear the app's own write, and for a write
    // that would follow it to come due.
    let settle = Instant::now() + Duration::from_millis(500);
    while Instant::now() < settle {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    cx.executor().advance_clock(SAVED);
    cx.run_until_parked();
    assert_eq!(
        a.read_with(cx, |a, _| a.changed),
        2,
        "its own write is no edit"
    );
    let again = std::fs::metadata(&settings)
        .and_then(|m| m.modified())
        .unwrap();
    assert_eq!(written, again, "written once");

    // A file that does not read is reported; the last good settings stay.
    std::fs::write(&settings, "{not json").expect("a broken edit");
    until(cx, "the failure on the status line", |cx| {
        status(&shell, cx).contains("does not read")
    });
    assert!(shell.read_with(cx, |s, cx| {
        s.hub()
            .read(cx)
            .frame
            .read(cx)
            .status
            .as_ref()
            .unwrap()
            .failure
    }));
    assert_eq!(
        in_app(cx).value("toy-a", "loud"),
        Some(&serde_json::json!(false))
    );
    assert_eq!(a.read_with(cx, |a, _| a.changed), 2);
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

#[gpui::test]
fn a_reveal_marked_beside_is_answered_beside_the_asker(cx: &mut TestAppContext) {
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("reveal-beside");
    // The fake node and the link run on their own threads.
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    cx.run_until_parked();
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy-a"));
    let alpha_host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    let item = |beside| Ask::Reveal {
        what: "item".into(),
        id: "ahjo-7".into(),
        node: None,
        part: None,
        beside,
    };
    let b = BETA.with(|b| b.borrow().clone()).expect("Beta was made");

    // Beside: Alpha stays shown, Beta's answer in the panel beside it.
    cx.update(|_, cx| alpha_host.ask(item(true), cx))
        .expect("Beta answers items");
    cx.run_until_parked();
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy-a"));
    assert_eq!(
        b.read_with(cx, |b, _| b.opened.clone()),
        Some(("ahjo-7".into(), "toy-a"))
    );
    let beta_host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-b", &[]));
    assert!(cx.update(|_, cx| beta_host.panel_shows("note", cx)));
    assert!(
        cx.debug_bounds("toy-beside").is_some(),
        "drawn beside Alpha"
    );

    // Not beside: Beta comes forward.
    cx.update(|_, cx| alpha_host.ask(item(false), cx))
        .expect("Beta answers items");
    cx.run_until_parked();
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy-b"));
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

#[gpui::test]
fn the_panel_keeps_a_tab_for_each_content_and_never_keeps_the_keys(cx: &mut TestAppContext) {
    use ahjo_app_kit::panel::Panel;
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("one-panel");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    cx.run_until_parked();
    let alpha_host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    let width = |cx: &mut VisualTestContext, name: &'static str| {
        cx.debug_bounds(name).map(|b| f32::from(b.size.width))
    };
    let whole = width(cx, "toy-a-page").expect("Alpha drawn");
    // The panel opens at the width kept, less what the page must keep.
    let panel_width = cx
        .update(|_, cx| alpha_host.panel_width(cx))
        .min(whole - size::PANEL_PAGE_MIN);
    let settled = |cx: &mut VisualTestContext, open: bool| {
        until(cx, "the panel to settle", |cx| {
            let page = width(cx, "toy-a-page").unwrap_or_default();
            match open {
                true => {
                    cx.debug_bounds("panel-right").is_some()
                        && (whole - page - panel_width).abs() < 1.
                }
                false => cx.debug_bounds("panel-right").is_none() && (whole - page).abs() < 1.,
            }
        });
    };
    let focused = |cx: &mut VisualTestContext, note: &Entity<Note>| {
        cx.update(|window, cx| note.read(cx).focus.is_focused(window))
    };

    // A content opens the panel: the page squeezes to make room for it,
    // under the one header.
    let first = cx.new(|cx| Note::new("note-1", cx));
    cx.update(|window, cx| {
        alpha_host.show_panel(Panel::new("first", first.clone()), cx);
        let focus = first.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    settled(cx, true);
    assert!(
        width(cx, "toy-a-page").expect("Alpha drawn") >= size::PANEL_PAGE_MIN,
        "the page keeps its least beside the panel"
    );
    assert!(
        cx.debug_bounds("note-1-head").is_some(),
        "its head in the header"
    );
    assert!(
        cx.debug_bounds("panel-back").is_none(),
        "nothing to go back to"
    );

    // A second opens in a tab beside it; the first's tab brings it back
    // with the keyboard in it, and there is no Back between them.
    let second = cx.new(|cx| Note::new("note-2", cx));
    cx.update(|window, cx| {
        alpha_host.show_panel(Panel::new("second", second.clone()), cx);
        let focus = second.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("note-2").is_some() && cx.debug_bounds("note-1").is_none());
    assert!(cx.debug_bounds("panel-back").is_none());
    click(cx, "panel-tab-toy-a/first");
    assert!(cx.debug_bounds("note-1").is_some() && cx.debug_bounds("note-2").is_none());
    assert!(focused(cx, &first), "the keyboard goes with it");
    assert!(cx.debug_bounds("panel-tab-toy-a/second").is_some());

    // Ctrl+W closes the tab shown: the other shows, the panel stays.
    click(cx, "panel-tab-toy-a/second");
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(cx.debug_bounds("panel-tab-toy-a/second").is_none());
    assert!(cx.debug_bounds("note-1").is_some());
    assert!(focused(cx, &first), "the keyboard stays in the panel");

    // One there for a single act goes with Escape; the panel stays.
    cx.update(|window, cx| {
        alpha_host.show_panel(Panel::new("second", second.clone()).passing(), cx);
        let focus = second.read(cx).focus.clone();
        window.focus(&focus, cx);
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("panel-tab-toy-a/second").is_none());
    assert!(cx.debug_bounds("note-1").is_some());
    assert!(focused(cx, &first), "the keyboard stays in the panel");

    // Escape at the first hides the panel: the page gets its room
    // and the keyboard back.
    cx.simulate_keystrokes("escape");
    settled(cx, false);
    assert!(cx.update(|window, cx| alpha().read(cx).focus.is_focused(window)));

    // Ctrl+B is the terminals' (tmux's prefix, an agent's background key):
    // the shell takes no part in it. The content's own key brings it back.
    cx.simulate_keystrokes("ctrl-b");
    settled(cx, false);
    cx.update(|_, cx| alpha_host.show_panel(Panel::new("first", first.clone()), cx));
    settled(cx, true);

    // A click on the page takes the keyboard and leaves the panel open;
    // Escape is then the page's.
    let page = cx.debug_bounds("toy-a-page").expect("Alpha drawn");
    cx.simulate_click(
        page.bottom_left() + point(px(20.), px(-20.)),
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert!(!focused(cx, &first));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("note-1").is_some(), "still open");
    let heard = |cx: &mut VisualTestContext| first.read_with(cx, |n, _| n.outside);
    assert_eq!(heard(cx), 1, "its content heard the click");
    // A drag on the page is no click, and a click in the panel is not one
    // outside it.
    let from = page.bottom_left() + point(px(20.), px(-20.));
    let to = from + point(px(0.), px(-40.));
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::none());
    click(cx, "note-1");
    assert_eq!(heard(cx), 1);
    // What is open over the page takes a press outside itself.
    // (The click that opens it is one on the page.)
    click(cx, "toy-menu");
    assert_eq!(heard(cx), 2);
    cx.simulate_click(from, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(heard(cx), 2, "that click closed the menu alone");

    // Hiding asks nothing: what it holds unsaved stays in its tab.
    first.update(cx, |n, _| n.unsaved = true);
    let asked = first.read_with(cx, |n, _| n.asked);
    click(cx, "panel-name-0");
    settled(cx, false);
    assert_eq!(first.read_with(cx, |n, _| n.asked), asked);
    cx.update(|_, cx| alpha_host.show_panel(Panel::new("first", first.clone()), cx));
    settled(cx, true);
    // Closing its tab asks first.
    click(cx, "panel-tab-close-toy-a/first");
    assert!(
        cx.debug_bounds("note-1").is_some(),
        "kept for its unsaved work"
    );
    assert_eq!(first.read_with(cx, |n, _| n.asked), asked + 1);
    first.update(cx, |n, _| n.unsaved = false);
    click(cx, "panel-tab-close-toy-a/first");
    settled(cx, false);

    // Its page taking it out: the panel closes, nothing left in it.
    cx.update(|_, cx| alpha_host.close_panel("first", cx));
    cx.update(|_, cx| alpha_host.close_panel("second", cx));
    cx.simulate_keystrokes("ctrl-b");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("panel-right").is_none(),
        "nothing to bring back"
    );
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// What the panel must hold to beyond one tab at a time: its keys work over
/// content that names no place for the keyboard; a page change brings back
/// no panel the user hid; Close others keeps the tab it was asked on; and
/// content there for one act is asked before the panel hides, also from
/// under a tab.
#[gpui::test]
fn the_panels_tabs_hold_together_across_pages_and_keys(cx: &mut TestAppContext) {
    use ahjo_app_kit::panel::Panel;
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("panel-tabs-hold");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    cx.run_until_parked();
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    let is_open =
        |cx: &mut VisualTestContext| shell.read_with(cx, |s, cx| s.hub().read(cx).panel_is_open());
    let notes: Vec<_> = ["one", "two", "three"]
        .map(|name| cx.new(|cx| Note::new(name, cx)))
        .into();
    let [one, two, three] = &notes[..] else {
        unreachable!()
    };

    // Two that name no place for the keyboard: Ctrl+W closes each in turn.
    for note in [one, two] {
        note.update(cx, |n, _| n.no_keys = true);
        let name = note.read_with(cx, |n, _| n.name);
        cx.update(|_, cx| host.show_panel(Panel::new(name, note.clone()), cx));
    }
    cx.run_until_parked();
    ahjo_testkit::app::click(cx, "panel-tab-toy-a/two");
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(is_open(cx) && cx.debug_bounds("one").is_some());
    assert!(cx.debug_bounds("panel-tab-toy-a/two").is_none());
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(!is_open(cx), "the last tab closed");

    // Hidden with a tab in it, the panel opens for a card of Alpha's alone:
    // on Beta it stays hidden, and on Alpha the card shows again.
    cx.update(|_, cx| {
        host.show_panel(Panel::new("one", one.clone()), cx);
        host.put_panel_away(cx);
    });
    cx.run_until_parked();
    assert!(!is_open(cx));
    let card = Panel::new("two", two.clone()).on_its_page().passing();
    cx.update(|_, cx| host.show_panel(card, cx));
    cx.run_until_parked();
    assert!(is_open(cx) && cx.debug_bounds("two").is_some());
    cx.update(|window, cx| shell.update(cx, |s, cx| s.show_id("toy-b", window, cx)));
    cx.run_until_parked();
    assert!(!is_open(cx), "the page change brought back a hidden panel");
    cx.update(|window, cx| shell.update(cx, |s, cx| s.show_id("toy-a", window, cx)));
    cx.run_until_parked();
    assert!(is_open(cx) && cx.debug_bounds("two").is_some());

    // Close others leaves the tab it was asked on, and the card under it.
    cx.update(|_, cx| {
        host.show_panel(Panel::new("three", three.clone()), cx);
        host.show_panel(Panel::new("one", one.clone()), cx);
    });
    cx.run_until_parked();
    ahjo_testkit::app::right_click(cx, "panel-tab-toy-a/three");
    ahjo_testkit::app::click(cx, "menu-label-Close others");
    cx.run_until_parked();
    assert!(cx.debug_bounds("three").is_some() && cx.debug_bounds("two").is_some());
    assert!(cx.debug_bounds("panel-tab-toy-a/one").is_none());

    // A card with unsaved work is asked before the panel hides, and keeps it.
    let asked = two.read_with(cx, |n, _| n.asked);
    two.update(cx, |n, _| n.unsaved = true);
    cx.update(|_, cx| host.put_panel_away(cx));
    cx.run_until_parked();
    assert!(is_open(cx) && cx.debug_bounds("three").is_some());
    assert_eq!(two.read_with(cx, |n, _| n.asked), asked + 1);
    // Without it both go.
    two.update(cx, |n, _| n.unsaved = false);
    cx.update(|_, cx| host.put_panel_away(cx));
    cx.run_until_parked();
    assert!(!is_open(cx));
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// What is there for one act (Send) stands under the tabs and leaves them
/// and the page as they are. In a window too low for both, the one asked
/// for last shows, and the other is back when it goes.
#[gpui::test]
fn what_is_there_for_one_act_stands_under_the_tabs(cx: &mut TestAppContext) {
    use ahjo_app_kit::panel::Panel;
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("panel-under");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, _| window.activate_window());
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    let high = gpui::size(px(1400.), px(900.));
    cx.simulate_resize(high);
    let [issue, file, send] =
        ["issue", "file", "send"].map(|name| cx.new(|cx| Note::new(name, cx)));
    let show = |cx: &mut VisualTestContext, note: &Entity<Note>, passing: bool| {
        cx.update(|window, cx| {
            let panel = Panel::new(note.read(cx).name, note.clone());
            host.show_panel(if passing { panel.passing() } else { panel }, cx);
            let focus = note.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
    };
    let focused = |cx: &mut VisualTestContext, note: &Entity<Note>| {
        cx.update(|window, cx| note.read(cx).focus.is_focused(window))
    };
    let drawn = |cx: &mut VisualTestContext, name: &'static str| cx.debug_bounds(name).is_some();
    show(cx, &file, false);
    show(cx, &issue, false);
    let slid_in = |cx: &mut VisualTestContext| {
        let panel = cx.debug_bounds("panel-right");
        panel.is_some_and(|b| b.size.width == px(size::PANEL))
    };
    until(cx, "the panel slid in", slid_in);
    let page = cx.debug_bounds("toy-a-page").expect("the page").size;

    show(cx, &send, true);
    let (above, under) = (
        cx.debug_bounds("issue").expect("the issue"),
        cx.debug_bounds("send").expect("Send"),
    );
    assert!(above.bottom() <= under.top(), "one under the other");
    assert!(!drawn(cx, "panel-tab-toy-a/send"), "it has no tab");
    assert_eq!(cx.debug_bounds("toy-a-page").expect("the page").size, page);
    // Another tab above leaves it as it is.
    click(cx, "panel-tab-toy-a/file");
    assert!(drawn(cx, "file") && drawn(cx, "send") && !drawn(cx, "issue"));
    // Escape above closes it first, and then hides the panel.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(drawn(cx, "file") && !drawn(cx, "send"));
    assert!(focused(cx, &file), "the keyboard stays where it was");

    // With the keyboard in it, it goes alone, by Ctrl+W too.
    show(cx, &send, true);
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(drawn(cx, "file") && !drawn(cx, "send") && focused(cx, &file));

    // Too low for both: Send covers the tabs until it closes.
    cx.simulate_resize(gpui::size(high.width, px(480.)));
    show(cx, &send, true);
    assert!(drawn(cx, "send") && !drawn(cx, "file"));
    // A tab asked for is seen, and Escape then hides what is in sight.
    show(cx, &issue, false);
    assert!(drawn(cx, "issue") && !drawn(cx, "send"));
    show(cx, &send, true);
    assert!(drawn(cx, "send") && !drawn(cx, "issue"));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(drawn(cx, "issue") && !drawn(cx, "send") && focused(cx, &issue));
    // Its Close, pressed with the mouse, gives the keyboard back as well.
    show(cx, &send, true);
    click(cx, "panel-close");
    assert!(drawn(cx, "issue") && !drawn(cx, "send") && focused(cx, &issue));
    // A page asked to put away its tab that Send covers shows it instead.
    show(cx, &send, true);
    cx.update(|_, cx| host.put_panel_away(cx));
    cx.run_until_parked();
    assert!(drawn(cx, "issue") && !drawn(cx, "send"));
    show(cx, &send, true);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    // From a hidden panel it opens alone, and leaves it hidden.
    cx.simulate_resize(high);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    show(cx, &send, true);
    assert!(drawn(cx, "send") && !drawn(cx, "issue"));
    until(cx, "the panel slid in again", slid_in);
    click(cx, "panel-close");
    assert!(!drawn(cx, "send"));
    assert!(!shell.read_with(cx, |s, cx| s.hub().read(cx).panel_is_open()));
    let in_shell = shell.read_with(cx, gpui::Focusable::focus_handle);
    let lost = cx.update(|window, _| in_shell.is_focused(window));
    assert!(!lost, "the page has the keyboard again");
    // Ctrl+W closes it with the keyboard on its head.
    show(cx, &send, true);
    until(cx, "the panel slid in once more", slid_in);
    let close = cx.debug_bounds("panel-close").expect("its Close");
    let head = gpui::point(close.left() - px(60.), close.center().y);
    cx.simulate_click(head, gpui::Modifiers::none());
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(!drawn(cx, "send"));
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// A tab put below from its menu stands in a part of its own, and what is
/// clicked in one part opens in the other. The line between them is dragged
/// and set even again; Ctrl+W closes the tab the keyboard is in; a part goes
/// with its last tab; and a low window has the part last used alone.
#[gpui::test]
fn a_panel_in_two_parts_keeps_one_in_view_while_the_other_changes(cx: &mut TestAppContext) {
    use ahjo_app_kit::panel::Panel;
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("panel-parts");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, _| window.activate_window());
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    let high = gpui::size(px(1400.), px(900.));
    cx.simulate_resize(high);
    let [issue, file, other, fourth] =
        ["issue", "file", "other", "fourth"].map(|name| cx.new(|cx| Note::new(name, cx)));
    let show = |cx: &mut VisualTestContext, note: &Entity<Note>| {
        cx.update(|window, cx| {
            host.show_panel(Panel::new(note.read(cx).name, note.clone()), cx);
            let focus = note.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
    };
    let focused = |cx: &mut VisualTestContext, note: &Entity<Note>| {
        cx.update(|window, cx| note.read(cx).focus.is_focused(window))
    };
    let drawn = |cx: &mut VisualTestContext, name: &'static str| cx.debug_bounds(name).is_some();
    let place = |cx: &mut VisualTestContext, name: &'static str| {
        cx.debug_bounds(name)
            .unwrap_or_else(|| panic!("{name} drawn"))
    };
    show(cx, &issue);
    show(cx, &file);
    assert!(!drawn(cx, "issue"), "in one part the new tab covers it");

    // Put below: both in view, the file with the keyboard.
    ahjo_testkit::app::right_click(cx, "panel-tab-toy-a/file");
    ahjo_testkit::app::click(cx, "menu-label-Put below");
    cx.run_until_parked();
    let (above, below) = (place(cx, "issue"), place(cx, "file"));
    assert!(above.bottom() <= below.top(), "one under the other");
    assert!(focused(cx, &file));

    // Opened from the issue, another stands in the file's part.
    let at = ahjo_testkit::app::held_still(cx, "issue").center();
    cx.simulate_click(at, gpui::Modifiers::none());
    show(cx, &other);
    assert!(drawn(cx, "issue") && drawn(cx, "other") && !drawn(cx, "file"));

    // A menu acts for the part it was opened in, its keys too; a press
    // elsewhere, in a layer over the page too, is in none, and what is
    // opened then stands in the part last used.
    let press = |cx: &mut VisualTestContext, name: &str| {
        let at = ahjo_testkit::app::held_still(cx, name).center();
        cx.simulate_click(at, gpui::Modifiers::none());
        cx.run_until_parked();
    };
    let opens_over_the_issue = |cx: &mut VisualTestContext| {
        show(cx, &fourth);
        let is_over = !drawn(cx, "issue");
        cx.update(|_, cx| host.close_panel("fourth", cx));
        cx.run_until_parked();
        assert!(drawn(cx, "issue") && drawn(cx, "other"), "as they were");
        is_over
    };
    press(cx, "issue");
    ahjo_testkit::app::right_click(cx, "panel-tab-toy-a/issue");
    cx.simulate_keystrokes("down escape");
    assert!(!opens_over_the_issue(cx), "opened from the issue's menu");
    press(cx, "issue");
    press(cx, "app-mark");
    assert!(opens_over_the_issue(cx), "opened from the bar");
    press(cx, "issue");
    cx.update(|_, cx| {
        let over = cx.new(|cx| Note::new("over", cx));
        host.layer(Layer::new("over", over), cx);
    });
    cx.run_until_parked();
    press(cx, "over");
    assert!(opens_over_the_issue(cx), "opened from the layer");
    cx.update(|_, cx| host.close_layer("over", cx));
    show(cx, &other);

    // The line between them is dragged, and a double click sets it even.
    let line = shell.read_with(cx, |s, cx| {
        let panel = s.hub().read(cx).panel();
        format!(
            "panel-line-{}",
            panel.holding("toy-a/other").expect("its part")
        )
    });
    let even = place(cx, "issue").size.height;
    let from = ahjo_testkit::app::held_still(cx, &line).center();
    let to = gpui::point(from.x, from.y + px(120.));
    let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_down(from, left, none);
    cx.simulate_mouse_move(to, left, none);
    cx.simulate_mouse_up(to, left, none);
    cx.run_until_parked();
    let taller = place(cx, "issue").size.height - even;
    assert!((f32::from(taller) - 120.).abs() < 2., "{taller}");

    // At its end in a lower window, a drag further moves nothing, and the
    // shares are as they were with the height back.
    let down = |cx: &mut VisualTestContext, by: f32| {
        let from = ahjo_testkit::app::held_still(cx, &line).center();
        let to = gpui::point(from.x, from.y + px(by));
        cx.simulate_mouse_down(from, left, none);
        cx.simulate_mouse_move(to, left, none);
        cx.simulate_mouse_up(to, left, none);
        cx.run_until_parked();
    };
    down(cx, 2000.);
    let least = place(cx, "other").size.height;
    cx.simulate_resize(gpui::size(high.width, px(600.)));
    down(cx, 40.);
    cx.simulate_resize(high);
    cx.run_until_parked();
    assert_eq!(place(cx, "other").size.height, least);
    let on_line = ahjo_testkit::app::held_still(cx, &line).center();
    for click_count in [1, 2] {
        cx.simulate_event(gpui::MouseDownEvent {
            position: on_line,
            button: left,
            modifiers: none,
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position: on_line,
            button: left,
            modifiers: none,
            click_count,
        });
    }
    cx.run_until_parked();
    assert_eq!(place(cx, "issue").size.height, even);

    // A content's own key asks whether the keyboard is in its part.
    let has_keys = |cx: &mut VisualTestContext, name: &'static str| {
        cx.update(|window, cx| host.panel_has_keys(name, window, cx))
    };
    assert!(has_keys(cx, "other") && !has_keys(cx, "issue"));

    // Too low for two, the part last used stands alone; both are back as
    // they were with the room.
    let shared = place(cx, "issue").size.height;
    cx.simulate_resize(gpui::size(high.width, px(400.)));
    cx.run_until_parked();
    assert!(drawn(cx, "other") && !drawn(cx, "issue"));
    cx.simulate_resize(high);
    cx.run_until_parked();
    assert_eq!(place(cx, "issue").size.height, shared);

    // Ctrl+W closes the tab the keyboard is in, and the one before it in
    // that part shows with the keyboard; the last takes the part with it.
    cx.update(|window, cx| window.focus(&other.read(cx).focus.clone(), cx));
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(drawn(cx, "issue") && drawn(cx, "file") && !drawn(cx, "other"));
    assert!(focused(cx, &file));
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(drawn(cx, "issue") && !drawn(cx, "file") && focused(cx, &issue));
    assert!(place(cx, "issue").size.height > shared, "it has the height");

    // Alone in its part, a tab is put into the next one.
    show(cx, &file);
    ahjo_testkit::app::right_click(cx, "panel-tab-toy-a/file");
    ahjo_testkit::app::click(cx, "menu-label-Put above");
    cx.run_until_parked();
    assert!(place(cx, "file").bottom() <= place(cx, "issue").top());
    ahjo_testkit::app::right_click(cx, "panel-tab-toy-a/file");
    ahjo_testkit::app::click(cx, "menu-label-Put below");
    cx.run_until_parked();
    assert!(drawn(cx, "file") && !drawn(cx, "issue") && focused(cx, &file));
    assert!(drawn(cx, "panel-tab-toy-a/issue"), "in one part again");

    // With no room for two, none is offered, nor does a drop make one.
    cx.simulate_resize(gpui::size(high.width, px(400.)));
    ahjo_testkit::app::right_click(cx, "panel-tab-toy-a/file");
    assert!(drawn(cx, "menu-label-Close"), "the tab's menu");
    assert!(!drawn(cx, "menu-label-Put below"));
    cx.simulate_keystrokes("escape");
    let from = ahjo_testkit::app::held_still(cx, "panel-tab-toy-a/file").center();
    let low = place(cx, "panel-right");
    let to = gpui::point(low.center().x, low.bottom() - px(40.));
    cx.simulate_mouse_down(from, left, none);
    cx.simulate_mouse_move(from + gpui::point(px(12.), px(12.)), left, none);
    cx.simulate_mouse_move(to, left, none);
    cx.simulate_mouse_up(to, left, none);
    cx.simulate_resize(high);
    cx.run_until_parked();
    assert!(!(drawn(cx, "issue") && drawn(cx, "file")), "still one part");
    show(cx, &file);

    // Dragged to the lower half, it has a part of its own there.
    let from = ahjo_testkit::app::held_still(cx, "panel-tab-toy-a/file").center();
    let low = place(cx, "panel-right");
    let to = gpui::point(low.center().x, low.bottom() - px(40.));
    cx.simulate_mouse_down(from, left, none);
    cx.simulate_mouse_move(from + gpui::point(px(12.), px(12.)), left, none);
    cx.simulate_mouse_move(to, left, none);
    cx.simulate_mouse_up(to, left, none);
    cx.run_until_parked();
    assert!(place(cx, "issue").bottom() <= place(cx, "file").top());
    assert!(focused(cx, &file));

    // Hidden and shown, both parts are back.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!shell.read_with(cx, |s, cx| s.hub().read(cx).panel_is_open()));
    show(cx, &file);
    assert!(drawn(cx, "issue") && drawn(cx, "file"));
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// Each panel's name is on the bar: a press shows it with its tabs as they
/// were left, in the one width, or hides it. A new one lists what can be
/// opened in it and has its name typed in place; a tab is moved to another
/// from its menu; and one with unsaved work is asked before it is removed.
#[gpui::test]
fn each_of_the_users_panels_comes_back_from_its_name(cx: &mut TestAppContext) {
    use ahjo_app_kit::panel::Panel;
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("panel-names");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, _| window.activate_window());
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    cx.simulate_resize(gpui::size(px(1400.), px(900.)));
    let [one, two, three] = ["one", "two", "three"].map(|name| cx.new(|cx| Note::new(name, cx)));
    let show = |cx: &mut VisualTestContext, note: &Entity<Note>| {
        cx.update(|window, cx| {
            host.show_panel(Panel::new(note.read(cx).name, note.clone()), cx);
            let focus = note.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
    };
    let drawn = |cx: &mut VisualTestContext, name: &'static str| cx.debug_bounds(name).is_some();
    let names = |cx: &mut VisualTestContext| -> Vec<String> {
        shell.read_with(cx, |s, cx| {
            let panels = s.hub().read(cx).panels.all().iter();
            panels.map(|p| p.name().to_owned()).collect()
        })
    };
    let page_width =
        |cx: &mut VisualTestContext| cx.debug_bounds("toy-a-page").expect("Alpha").size.width;
    let hidden = |cx: &mut VisualTestContext| {
        until(cx, "the panel gone", |cx| {
            cx.debug_bounds("panel-right").is_none()
        });
    };

    show(cx, &one);
    show(cx, &two);
    until(cx, "the panel slid in", |cx| {
        cx.debug_bounds("panel-right")
            .is_some_and(|b| b.size.width >= px(size::PANEL - 0.5))
    });
    let beside = page_width(cx);
    // Its name hides it and shows it, the keyboard given back to the page;
    // so does its shortcut.
    click(cx, "panel-name-0");
    hidden(cx);
    assert!(cx.update(|window, cx| alpha().read(cx).focus.is_focused(window)));
    click(cx, "panel-name-0");
    assert!(drawn(cx, "two"));
    cx.simulate_keystrokes("ctrl-shift-h");
    hidden(cx);
    cx.simulate_keystrokes("ctrl-shift-h");
    cx.run_until_parked();
    assert!(drawn(cx, "two"));

    // A new one lists what can be opened, and is named in place.
    click(cx, "panel-add");
    assert!(drawn(cx, "panel-offers") && drawn(cx, "panel-name-field"));
    cx.simulate_input("Review");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(names(cx), ["Panel", "Review"]);
    assert!(!drawn(cx, "panel-name-field"));
    // Hidden while empty, it gives the keyboard back to the page.
    let offers = cx.debug_bounds("panel-offers").expect("the offers");
    cx.simulate_click(offers.center(), gpui::Modifiers::default());
    cx.run_until_parked();
    assert!(!cx.update(|window, cx| alpha().read(cx).focus.is_focused(window)));
    click(cx, "panel-name-1");
    hidden(cx);
    assert!(cx.update(|window, cx| alpha().read(cx).focus.is_focused(window)));
    click(cx, "panel-name-1");
    show(cx, &three);
    assert!(drawn(cx, "three") && !drawn(cx, "panel-offers"));

    // One shows at a time, each as it was left, and the page keeps its room.
    click(cx, "panel-name-0");
    assert!(drawn(cx, "two") && !drawn(cx, "three"));
    until(cx, "the page as wide as before", |cx| {
        (page_width(cx) - beside).abs() < px(1.)
    });
    click(cx, "panel-name-1");
    assert!(drawn(cx, "three") && !drawn(cx, "two"));
    until(cx, "the page as wide as before", |cx| {
        (page_width(cx) - beside).abs() < px(1.)
    });

    // An emptied name leaves the one it had.
    ahjo_testkit::app::right_click(cx, "panel-name-1");
    ahjo_testkit::app::click(cx, "menu-label-Rename");
    cx.run_until_parked();
    cx.simulate_keystrokes("backspace enter");
    cx.run_until_parked();
    assert_eq!(names(cx), ["Panel", "Review"]);

    // Moved, a tab is in the other panel alone.
    click(cx, "panel-name-0");
    ahjo_testkit::app::right_click(cx, "panel-tab-toy-a/two");
    ahjo_testkit::app::click(cx, "menu-label-Move to Review");
    cx.run_until_parked();
    let panels_with = |cx: &mut VisualTestContext, name: &str| -> Vec<String> {
        shell.read_with(cx, |s, cx| {
            let panels = s.hub().read(cx).panels.all().iter();
            let with = panels.filter(|p| p.parts().get(&format!("toy-a/{name}")).is_some());
            with.map(|p| p.name().to_owned()).collect()
        })
    };
    assert_eq!(panels_with(cx, "two"), ["Review"]);
    assert_eq!(panels_with(cx, "one"), ["Panel"]);

    // Removing the one with unsaved work shows it and stays; then it goes,
    // and the only one left cannot.
    click(cx, "panel-name-0");
    until(cx, "the first shown", |cx| cx.debug_bounds("one").is_some());
    three.update(cx, |n, _| n.unsaved = true);
    let remove = |cx: &mut VisualTestContext| {
        ahjo_testkit::app::right_click(cx, "panel-name-1");
        ahjo_testkit::app::click(cx, "menu-label-Remove");
        cx.run_until_parked();
    };
    remove(cx);
    assert!(drawn(cx, "three"), "what keeps it is shown");
    assert_eq!(names(cx), ["Panel", "Review"]);
    let is_closed =
        |cx: &mut VisualTestContext, note: &Entity<Note>| note.read_with(cx, |n, _| n.is_closed);
    assert!(!is_closed(cx, &two), "refused, nothing in it ended");
    three.update(cx, |n, _| n.unsaved = false);
    // What is there for one act beside another panel stays.
    click(cx, "panel-name-0");
    let act = cx.new(|cx| Note::new("act", cx));
    cx.update(|_, cx| host.show_panel(Panel::new("act", act.clone()).passing(), cx));
    cx.run_until_parked();
    remove(cx);
    assert!(is_closed(cx, &two) && is_closed(cx, &three));
    assert!(drawn(cx, "act") && !is_closed(cx, &act));
    cx.update(|_, cx| host.close_panel("act", cx));
    cx.run_until_parked();
    assert_eq!(names(cx), ["Panel"]);
    assert!(panels_with(cx, "two").is_empty());
    ahjo_testkit::app::right_click(cx, "panel-name-0");
    assert!(!drawn(cx, "menu-label-Remove"));
    cx.simulate_keystrokes("escape");

    // Without room for every name, the shown one's stands for all and lists
    // them.
    click(cx, "panel-add");
    cx.simulate_input("A panel for the plan");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let is_folded = |cx: &mut VisualTestContext| {
        shell
            .read_with(cx, |s, cx| {
                let all = s.hub().read(cx).panels.all();
                all.iter().map(|p| p.id()).collect::<Vec<_>>()
            })
            .into_iter()
            .filter(|id| {
                let name: &'static str = Box::leak(format!("panel-name-{id}").into_boxed_str());
                cx.debug_bounds(name).is_some()
            })
            .count()
            == 1
    };
    assert!(!is_folded(cx));
    cx.simulate_resize(gpui::size(px(560.), px(900.)));
    cx.run_until_parked();
    assert!(is_folded(cx));
    let shown = shell.read_with(cx, |s, cx| s.hub().read(cx).panels.current().id());
    ahjo_testkit::app::click(cx, &format!("panel-name-{shown}"));
    ahjo_testkit::app::click(cx, "menu-label-Panel");
    cx.run_until_parked();
    let now = shell.read_with(cx, |s, cx| s.hub().read(cx).panels.current().id());
    assert_eq!(now, 0);
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// What is there for one act and waits for the user is said by the name of the
/// panel last shown while it is out of view, and a press there shows it, the
/// tabs hidden or not, until its page lets go of it.
#[gpui::test]
fn what_waits_for_the_user_is_said_while_out_of_view(cx: &mut TestAppContext) {
    use ahjo_app_kit::panel::Panel;
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("panel-holds");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    cx.run_until_parked();
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    let [tab, send] = ["one", "send"].map(|name| cx.new(|cx| Note::new(name, cx)));
    let drawn = |cx: &mut VisualTestContext, name: &'static str| {
        cx.run_until_parked();
        cx.debug_bounds(name).is_some()
    };
    cx.update(|_, cx| {
        host.show_panel(Panel::new("one", tab), cx);
        host.hold_panel(Panel::new("send", send).passing(), cx);
    });
    for _ in 0..2 {
        assert!(drawn(cx, "panel-news-0") && !drawn(cx, "send"));
        click(cx, "panel-name-0");
        assert!(drawn(cx, "send") && drawn(cx, "one") && !drawn(cx, "panel-news-0"));
        // Hides both.
        click(cx, "panel-name-0");
        until(cx, "the panel away", |cx| !drawn(cx, "one"));
    }
    click(cx, "panel-add");
    cx.simulate_keystrokes("escape");
    assert!(drawn(cx, "panel-news-1") && !drawn(cx, "panel-news-0"));
    cx.update(|_, cx| host.let_go_panel("send", cx));
    assert!(!drawn(cx, "panel-news-1"));
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// The top edge of what is there for one act gives it more or less of the
/// panel, which is kept; a press that moves nothing keeps nothing, and a
/// double click gives back its share.
#[gpui::test]
fn what_is_there_for_one_act_is_dragged_by_its_top_edge(cx: &mut TestAppContext) {
    use ahjo_app_kit::panel::Panel;
    use ahjo_app_kit::theme::size;
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("panel-passing-height");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    cx.run_until_parked();
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    cx.simulate_resize(gpui::size(px(1400.), px(1100.)));
    let [tab, send] = ["one", "send"].map(|name| cx.new(|cx| Note::new(name, cx)));
    cx.update(|_, cx| host.show_panel(Panel::new("send", send.clone()).passing(), cx));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("panel-under-line").is_none(),
        "alone it has no edge to drag"
    );
    cx.update(|_, cx| {
        host.show_panel(Panel::new("one", tab.clone()), cx);
        host.show_panel(Panel::new("send", send.clone()).passing(), cx);
    });
    cx.run_until_parked();
    let kept = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, cx| {
            s.hub()
                .read(cx)
                .settings
                .passing_heights
                .get("toy-a/send")
                .copied()
        })
    };
    let tall = |cx: &mut VisualTestContext| {
        let top = ahjo_testkit::app::held_still(cx, "panel-under-line").top();
        1100. - f32::from(top)
    };
    let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::none());
    let drag = |cx: &mut VisualTestContext, by: &[f32]| {
        let from = ahjo_testkit::app::held_still(cx, "panel-under-line").center();
        let to = |by: f32| gpui::point(from.x, from.y + px(by));
        cx.simulate_mouse_down(from, left, none);
        for by in by {
            cx.simulate_mouse_move(to(*by), left, none);
        }
        cx.simulate_mouse_up(to(by.last().copied().unwrap_or(0.)), left, none);
        cx.run_until_parked();
    };
    let share = tall(cx);
    drag(cx, &[]);
    assert_eq!(kept(cx), None, "a press keeps nothing");
    drag(cx, &[-60., 0.]);
    assert_eq!(kept(cx), None, "nor does a drag back to where it began");
    drag(cx, &[-60., -120.]);
    assert!((tall(cx) - share - 120.).abs() < 2., "{} {share}", tall(cx));
    drag(cx, &[900.]);
    assert_eq!(kept(cx), Some(size::PASSING_LEAST));
    drag(cx, &[-1000.]);
    let most = 1100. - size::TAB_BAR - size::PART_MIN;
    assert_eq!(kept(cx), Some(most), "the tabs over it keep their least");
    // Another has its own height, and this one's waits for it.
    let card = cx.new(|cx| Note::new("card", cx));
    cx.update(|_, cx| host.show_panel(Panel::new("card", card).passing(), cx));
    assert!((tall(cx) - share).abs() < 2., "{} {share}", tall(cx));
    cx.update(|_, cx| host.close_panel("card", cx));
    assert!((tall(cx) - most).abs() < 2., "{} {most}", tall(cx));
    // A lower window takes from it, and the height kept waits.
    cx.simulate_resize(gpui::size(px(1400.), px(800.)));
    cx.run_until_parked();
    assert!(cx.debug_bounds("one").is_some() && cx.debug_bounds("send").is_some());
    assert_eq!(kept(cx), Some(most));
    cx.simulate_resize(gpui::size(px(1400.), px(1100.)));
    cx.run_until_parked();
    let read = || {
        let text = std::fs::read_to_string(&settings).ok()?;
        ahjo_app_kit::settings::Settings::parse(&text)
            .expect("parsed")
            .passing_heights
            .get("toy-a/send")
            .copied()
    };
    for _ in 0..200 {
        if read() == Some(most) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(1));
        cx.run_until_parked();
    }
    assert_eq!(read(), Some(most), "the next run has it");
    let at = ahjo_testkit::app::held_still(cx, "panel-under-line").center();
    for count in 1..=2 {
        cx.simulate_event(gpui::MouseDownEvent {
            button: left,
            position: at,
            click_count: count,
            ..Default::default()
        });
        cx.simulate_event(gpui::MouseUpEvent {
            button: left,
            position: at,
            click_count: count,
            ..Default::default()
        });
    }
    cx.run_until_parked();
    assert_eq!(kept(cx), None);
    assert!((tall(cx) - share).abs() < 1.);
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// Sizes the app saved before are those it opens with. In a window too small
/// for them, a press on an edge, which is not a drag, leaves them as chosen
/// (ahjo-s8on4.1).
#[gpui::test]
fn sizes_saved_before_outlive_a_press_in_a_small_window(cx: &mut TestAppContext) {
    use ahjo_app_kit::hub::SideOn;
    use ahjo_app_kit::panel::Panel;
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("sizes-before");
    let saved = r#"{
        "side_width": 412.5,
        "panel_width": 640.0,
        "wide_panel_width": 930.0,
        "passing_heights": {"toy-a/send": 560.0},
        "columns": {"settings": 333.0}
    }"#;
    std::fs::write(&settings, saved).expect("written");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    let [tab, send] = ["one", "send"].map(|name| cx.new(|cx| Note::new(name, cx)));
    cx.simulate_resize(gpui::size(px(1800.), px(1100.)));
    cx.update(|_, cx| {
        host.lend_side(cx.new(|_| Section("side-a")).into(), SideOn::EveryPage, cx);
        host.show_panel(Panel::new("one", tab), cx);
        host.show_panel(Panel::new("send", send).passing(), cx);
    });
    // How large each is drawn: the side column, the panel and what is under
    // its tabs.
    let drawn = |cx: &mut VisualTestContext, wide: f32, high: f32| {
        let [side, panel, under] = ["side-grip", "panel-grip", "panel-under-line"]
            .map(|name| ahjo_testkit::app::held_still(cx, name));
        [
            f32::from(side.left()),
            wide - f32::from(panel.left()),
            high - f32::from(under.top()),
        ]
    };
    let whole = drawn(cx, 1800., 1100.);
    let chosen = [412.5, 640., 560.];
    let is_near = |a: [f32; 3], b: [f32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 2.);
    assert!(is_near(whole, chosen), "{whole:?}");

    let sizes = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, cx| {
            let s = &s.hub().read(cx).settings;
            let heights = s.passing_heights.clone();
            (s.side_width, s.panel_width, s.wide_panel_width, heights)
        })
    };
    let before = sizes(cx);
    cx.simulate_resize(gpui::size(px(900.), px(700.)));
    let small = drawn(cx, 900., 700.);
    assert!(small[1] < 600. && small[2] < 540., "{small:?}");
    for name in ["side-grip", "panel-grip", "panel-under-line"] {
        let at = ahjo_testkit::app::held_still(cx, name).center();
        cx.simulate_mouse_down(at, gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_up(at, gpui::MouseButton::Left, gpui::Modifiers::none());
        assert_eq!(sizes(cx), before, "a press on {name}");
    }
    // Nor does a drag that finds no room change them.
    for (name, x, y) in [("panel-grip", -40., 0.), ("panel-under-line", 0., -40.)] {
        let from = ahjo_testkit::app::held_still(cx, name).center();
        let to = from + gpui::point(px(x), px(y));
        let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_down(from, left, none);
        cx.simulate_mouse_move(to, left, none);
        cx.simulate_mouse_up(to, left, none);
        assert_eq!(sizes(cx), before, "a drag of {name}");
    }
    cx.simulate_resize(gpui::size(px(1800.), px(1100.)));
    assert!(is_near(drawn(cx, 1800., 1100.), chosen));
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// With three parts and Send in a window 950 high, the part Send was opened
/// from stays in view, the one used longest ago gives way whichever other is
/// pressed, and it is back when Send goes.
#[gpui::test]
fn send_leaves_the_part_it_was_opened_from_in_view(cx: &mut TestAppContext) {
    use ahjo_app_kit::panel::Panel;
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("panel-send-parts");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    cx.run_until_parked();
    cx.update(|window, _| window.activate_window());
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    cx.simulate_resize(gpui::size(px(1400.), px(950.)));
    let [one, two, three, send] =
        ["one", "two", "three", "send"].map(|name| cx.new(|cx| Note::new(name, cx)));
    let show = |cx: &mut VisualTestContext, note: &Entity<Note>, passing: bool| {
        cx.update(|window, cx| {
            let panel = Panel::new(note.read(cx).name, note.clone());
            host.show_panel(if passing { panel.passing() } else { panel }, cx);
            let focus = note.read(cx).focus.clone();
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
    };
    let drawn = |cx: &mut VisualTestContext| {
        let mut names = vec!["one", "two", "three", "send"];
        names.retain(|name| cx.debug_bounds(name).is_some());
        names
    };
    let press = |cx: &mut VisualTestContext, name: &str| {
        let at = ahjo_testkit::app::held_still(cx, name).center();
        cx.simulate_click(at, gpui::Modifiers::none());
        cx.run_until_parked();
    };
    show(cx, &one, false);
    for note in [&two, &three] {
        show(cx, note, false);
        let name = note.read_with(cx, |n, _| n.name);
        ahjo_testkit::app::right_click(cx, &format!("panel-tab-toy-a/{name}"));
        ahjo_testkit::app::click(cx, "menu-label-Put below");
        cx.run_until_parked();
    }
    assert_eq!(drawn(cx), ["one", "two", "three"]);

    // They stand one, three, two. With the lowest at its least height, the
    // line above the middle one goes as far as it is dragged, and the lowest
    // keeps its height.
    let height = |cx: &mut VisualTestContext, name: &'static str| {
        f32::from(cx.debug_bounds(name).expect("drawn").size.height)
    };
    let drag = |cx: &mut VisualTestContext, name: &str, by: f32| {
        let line = shell.read_with(cx, |s, cx| {
            let part = s.hub().read(cx).panel().holding(&format!("toy-a/{name}"));
            format!("panel-line-{}", part.expect("its part"))
        });
        let from = ahjo_testkit::app::held_still(cx, &line).center();
        let to = gpui::point(from.x, from.y + px(by));
        let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::none());
        cx.simulate_mouse_down(from, left, none);
        cx.simulate_mouse_move(to, left, none);
        cx.simulate_mouse_up(to, left, none);
        cx.run_until_parked();
    };
    drag(cx, "two", 400.);
    let (one_was, least) = (height(cx, "one"), height(cx, "two"));
    drag(cx, "three", 30.);
    assert!((height(cx, "one") - one_was - 30.).abs() < 2.);
    assert!((height(cx, "two") - least).abs() < 2.);

    for name in ["one", "three", "two"] {
        press(cx, name);
    }
    show(cx, &send, true);
    assert_eq!(drawn(cx), ["two", "three", "send"]);
    for name in ["three", "two"] {
        press(cx, name);
        assert_eq!(drawn(cx), ["two", "three", "send"], "{name} pressed");
    }
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(drawn(cx), ["one", "two", "three"]);

    // Too low for a part beside it, Send covers them all, and Ctrl+W on the
    // panel closes it, not a tab under it.
    cx.simulate_resize(gpui::size(px(1400.), px(400.)));
    show(cx, &send, true);
    assert_eq!(drawn(cx), ["send"]);
    let panel = shell.read_with(cx, |s, cx| s.hub().read(cx).panel_focus.clone());
    cx.update(|window, cx| window.focus(&panel, cx));
    cx.simulate_keystrokes("ctrl-w");
    cx.simulate_resize(gpui::size(px(1400.), px(950.)));
    cx.run_until_parked();
    assert_eq!(drawn(cx), ["one", "two", "three"]);
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// The list of tabs stands at the row's end from the first tab that does
/// not fit, not one later, and not while all of them do.
#[gpui::test]
fn the_list_of_tabs_comes_with_the_first_that_does_not_fit(cx: &mut TestAppContext) {
    use ahjo_app_kit::panel::Panel;
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("tabs-past-the-row");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    cx.run_until_parked();
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    for n in 0..30 {
        let name: &'static str = format!("many-{n}").leak();
        let note = cx.new(|cx| Note::new(name, cx));
        cx.update(|_, cx| host.show_panel(Panel::new(name, note), cx));
        let tab: &'static str = format!("panel-tab-toy-a/{name}").leak();
        until(cx, "its tab in sight", |cx| {
            let row = cx.debug_bounds("panel-tabs").expect("the row");
            cx.debug_bounds(tab).is_some_and(|t| {
                t.left() >= row.left() - px(1.) && t.right() <= row.right() + px(1.)
            })
        });
        let row = cx.debug_bounds("panel-tabs").expect("the row");
        let first = cx.debug_bounds("panel-tab-toy-a/many-0").expect("a tab");
        let is_past = first.left() < row.left() - px(1.);
        let is_listed = cx.debug_bounds("panel-open-list").is_some();
        assert_eq!(is_listed, is_past, "with {} tabs", n + 1);
        if is_past {
            assert!(n > 1);
            let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
            return;
        }
    }
    panic!("thirty tabs fit");
}

/// Thirty tabs do not fit: the list names every one of them, and the one
/// chosen is brought into sight.
#[gpui::test]
fn every_one_of_thirty_tabs_can_be_reached(cx: &mut TestAppContext) {
    use ahjo_app_kit::panel::Panel;
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let settings = settings_path("thirty-tabs");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    cx.run_until_parked();
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    for n in 0..30 {
        let name: &'static str = format!("many-{n}").leak();
        let note = cx.new(|cx| Note::new(name, cx));
        cx.update(|_, cx| host.show_panel(Panel::new(name, note), cx));
    }
    let in_sight = |cx: &mut VisualTestContext, tab: &'static str| {
        let row = cx.debug_bounds("panel-tabs").expect("the row");
        cx.debug_bounds(tab).is_some_and(|tab| {
            tab.left() >= row.left() - px(1.) && tab.right() <= row.right() + px(1.)
        })
    };
    until(cx, "the last in sight", |cx| {
        in_sight(cx, "panel-tab-toy-a/many-29")
    });
    assert!(!in_sight(cx, "panel-tab-toy-a/many-0"));
    // A narrower window narrows the panel: the tab shown stays in sight.
    let wide = cx.debug_bounds("panel-tabs").expect("the row").size.width;
    let before = cx.update(|window, _| window.viewport_size());
    cx.simulate_resize(gpui::size(px(900.), before.height));
    until(cx, "it in sight in a narrower panel", |cx| {
        let row = cx.debug_bounds("panel-tabs").expect("the row");
        row.size.width < wide && in_sight(cx, "panel-tab-toy-a/many-29")
    });
    cx.simulate_resize(before);
    click(cx, "panel-open-list");
    click(cx, "menu-label-many-0");
    until(cx, "the first in sight", |cx| {
        cx.debug_bounds("many-0").is_some() && in_sight(cx, "panel-tab-toy-a/many-0")
    });
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// A page's popup stands only over its page: shown another page, its menu
/// closes and its form leaves the window undismissed, and comes back as
/// it was when its page shows again.
#[gpui::test]
fn a_pages_popups_stand_only_over_it(cx: &mut TestAppContext) {
    let heard = Arc::new(Mutex::new(vec![]));
    let node = fake_node(heard.clone());
    let settings = settings_path("parked");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    until(cx, "Alpha shown", |_| toy_channel(&heard, true) == 1);
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    let dismissed = std::rc::Rc::new(std::cell::Cell::new(0));
    cx.update(|_, cx| {
        let note = cx.new(|cx| Note::new("parked-note", cx));
        let gone = dismissed.clone();
        let form = Popup::beside(Spot::point(point(px(200.), px(200.))), note)
            .outside(Outside::Keep)
            .on_dismiss(move |_, _| gone.set(gone.get() + 1));
        host.popup(form, cx);
        let row = MenuRow::new("Toy row", |_, _| {});
        host.menu_on(vec![row], Spot::point(point(px(400.), px(200.))), cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("parked-note").is_some());
    assert!(cx.debug_bounds("menu-label-Toy row").is_some());

    let shown = |cx: &mut VisualTestContext, id| {
        shell.update_in(cx, |s, window, cx| s.show_id(id, window, cx));
        cx.run_until_parked();
    };
    shown(cx, "toy-b");
    assert!(cx.debug_bounds("parked-note").is_none(), "not over Beta");
    assert!(
        cx.debug_bounds("menu-label-Toy row").is_none(),
        "the menu closed"
    );
    assert_eq!(dismissed.get(), 0, "the form was not dismissed");

    shown(cx, "toy-a");
    assert!(cx.debug_bounds("parked-note").is_some(), "back over Alpha");
    assert!(
        cx.debug_bounds("menu-label-Toy row").is_none(),
        "a menu stays closed"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("parked-note").is_none(), "Escape closes it");
    assert_eq!(dismissed.get(), 1);
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// What a hidden page does to its popups holds: one it closes (a save
/// finishing) is gone when the page comes back, and one it opens (after a
/// node answer) waits for the page instead of standing over another.
#[gpui::test]
fn a_hidden_pages_popups_close_and_open_with_it(cx: &mut TestAppContext) {
    let heard = Arc::new(Mutex::new(vec![]));
    let node = fake_node(heard.clone());
    let settings = settings_path("parked-acts");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(path), window, cx)
    });
    until(cx, "Alpha shown", |_| toy_channel(&heard, true) == 1);
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy-a", &[]));
    let dismissed = std::rc::Rc::new(std::cell::Cell::new(0));
    let form = |name: &'static str, cx: &mut gpui::App| {
        let note = cx.new(|cx| Note::new(name, cx));
        let gone = dismissed.clone();
        Popup::beside(Spot::point(point(px(200.), px(200.))), note)
            .outside(Outside::Keep)
            .on_dismiss(move |_, _| gone.set(gone.get() + 1))
    };
    let id = cx.update(|_, cx| {
        let f = form("closed-note", cx);
        host.popup(f, cx)
    });
    let id = id.expect("the frame is there");
    cx.run_until_parked();
    assert!(cx.debug_bounds("closed-note").is_some());

    let shown = |cx: &mut VisualTestContext, id| {
        shell.update_in(cx, |s, window, cx| s.show_id(id, window, cx));
        cx.run_until_parked();
    };
    shown(cx, "toy-b");
    let frame = shell.read_with(cx, |s, cx| s.hub().read(cx).frame.clone());
    assert!(
        frame.read_with(cx, |f, _| f.popup(id).is_some()),
        "parked, still open"
    );
    cx.update(|_, cx| {
        host.close_popup(id, cx);
        let f = form("opened-note", cx);
        host.popup(f, cx);
        let row = MenuRow::new("Late row", |_, _| {});
        host.menu_on(vec![row], Spot::point(point(px(400.), px(200.))), cx);
    });
    cx.run_until_parked();
    assert_eq!(dismissed.get(), 1, "the closed form is dismissed");
    assert!(cx.debug_bounds("opened-note").is_none(), "not over Beta");
    assert!(
        cx.debug_bounds("menu-label-Late row").is_none(),
        "nor its menu"
    );
    assert!(frame.read_with(cx, |f, _| f.popup(id).is_none()));

    shown(cx, "toy-a");
    assert!(
        cx.debug_bounds("closed-note").is_none(),
        "closed stays closed"
    );
    assert!(
        cx.debug_bounds("opened-note").is_some(),
        "the new form stands"
    );
    assert!(
        cx.debug_bounds("menu-label-Late row").is_none(),
        "a menu is a moment's"
    );
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// The user's panels come back after a restart: each tab says its name, and
/// is read once it is first shown, when its node answers.
#[gpui::test]
fn the_users_panels_come_back_after_a_restart(cx: &mut TestAppContext) {
    let node = fake_node(Arc::new(Mutex::new(vec![])));
    let path = settings_path("panels-kept");
    let tab = |page: &str, name: &str, node: Option<&str>| {
        let mut tab = serde_json::json!({ "page": page, "name": name, "label": name });
        if let Some(node) = node {
            tab["node"] = node.into();
        }
        tab
    };
    let mut two = tab("toy-a", "two", Some("toy-node"));
    two["preview"] = true.into();
    two["place"] = "half way down".into();
    // A command opened it in the hidden panel, and the user has not seen it.
    let mut refused = tab("toy-a", "refused", None);
    refused["waits"] = true.into();
    let kept = serde_json::json!({
        "last": 0,
        "is_open": true,
        "all": [
            { "name": "Design", "last": 1, "parts": [
                { "share": 0.5, "shown": 0, "tabs": [tab("toy-a", "one", Some("toy-node")), two] },
                { "share": 0.5, "shown": 0, "tabs": [tab("toy-a", "three", Some("away-node"))] },
            ] },
            { "name": "Review", "parts": [
                { "share": 1.0, "shown": 1, "tabs": [
                    tab("no-such-page", "four", None),
                    refused,
                ] },
            ] },
        ],
    });
    // Nothing listens there.
    const AWAY: &str = "http://127.0.0.1:9";
    let away = serde_json::json!({ "away-node": {
        "device": "Laptop", "environment": "", "address": AWAY,
    } });
    // A file changed by hand names one twice: the panel has it once.
    let mut written = kept.clone();
    let again = tab("toy-a", "one", Some("toy-node"));
    let below = written["all"][0]["parts"][1]["tabs"].as_array_mut();
    below.expect("the tabs").push(again);
    let file = serde_json::json!({ "panel_width": 500.0, "others": [AWAY], "nodes": away, "panels": written });
    std::fs::write(&path, file.to_string()).expect("the settings");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let from = path.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(PAGES, Some(node), Some(from), window, cx)
    });
    cx.simulate_resize(gpui::size(px(1400.), px(900.)));
    let reopened = |cx: &mut VisualTestContext| alpha().read_with(cx, |a, _| a.reopened.clone());
    let drawn = |cx: &mut VisualTestContext, name: &'static str| cx.debug_bounds(name).is_some();

    until(cx, "the tab shown, once its node answered", |cx| {
        drawn(cx, "one")
    });
    assert_eq!(reopened(cx), ["one"], "the rest wait");
    let waits = "empty-It opens when Laptop answers.";
    assert!(drawn(cx, "panel-tab-toy-a/two") && drawn(cx, waits));
    let mut now = shell.update(cx, |s, cx| {
        s.hub().update(cx, |h, cx| {
            h.keep_panels(cx);
            serde_json::to_value(h.settings.panels.clone()).expect("they write")
        })
    });
    assert_eq!(now, kept, "kept as they came, shown or not");
    assert!(drawn(cx, "panel-news-1") && !drawn(cx, "panel-news-0"));

    click(cx, "panel-tab-toy-a/two");
    cx.run_until_parked();
    assert!(drawn(cx, "two"));
    assert_eq!(reopened(cx), ["one", "two"]);
    let is_preview = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, cx| s.hub().read(cx).panel().is_preview("toy-a/two"))
    };
    assert!(is_preview(cx), "still merely clicked");

    // What its page does not open says so, asked once, and can be closed;
    // so does what no page here knows.
    click(cx, "panel-name-1");
    cx.run_until_parked();
    assert!(!drawn(cx, "panel-news-1"), "it is seen");
    let gone = "empty-This app can no longer open it.";
    assert!(drawn(cx, gone));
    click(cx, "panel-tab-no-such-page/four");
    cx.run_until_parked();
    assert!(drawn(cx, gone));
    assert_eq!(reopened(cx), ["one", "two", "refused"]);
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(!drawn(cx, "panel-tab-no-such-page/four"));
    assert!(drawn(cx, "panel-tab-toy-a/refused"));
    cx.simulate_keystrokes("ctrl-w");
    cx.run_until_parked();
    assert!(!drawn(cx, "panel-tab-toy-a/refused"));

    // Closing the app writes them as they are now.
    shell.update(cx, |s, cx| assert!(s.saved(cx)));
    let text = std::fs::read_to_string(&path).expect("the settings");
    now = serde_json::from_str::<serde_json::Value>(&text).expect("they read")["panels"].take();
    assert_eq!(
        (&now["last"], &now["all"][0]["parts"][0]["shown"]),
        (&1.into(), &1.into())
    );
    assert_eq!(now["all"][1]["parts"], serde_json::json!([]));

    // Another app on the file writes its own panels: these stay as they are
    // here, and are not written back at once, which it would answer in turn.
    // (The write already due comes first.)
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    let mut other: serde_json::Value = serde_json::from_str(&text).expect("they read");
    other["panels"] = serde_json::Value::Null;
    other["size"] = 110.into();
    let theirs = other.to_string();
    std::fs::write(&path, &theirs).expect("their settings");
    until(cx, "their size", |cx| {
        shell.read_with(cx, |s, cx| s.hub().read(cx).settings.size == 110)
    });
    for _ in 0..5 {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(500));
        cx.run_until_parked();
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(std::fs::read_to_string(&path).expect("the file"), theirs);
    shell.update(cx, |s, cx| assert!(s.saved(cx)));
    let text = std::fs::read_to_string(&path).expect("the settings");
    let last: serde_json::Value = serde_json::from_str(&text).expect("they read");
    assert_eq!((&last["panels"], &last["size"]), (&now, &110.into()));
}
