//! What app tests share: a node served from a thread of its own while the
//! test drives the app on gpui's test platform ([`serve`]), waiting for what
//! the app shows ([`until`]) and clicking it ([`click`]), or acting while
//! a write is in flight ([`in_one_turn`]).
//!
//! Behind the `app` feature, so node crates do not build the GUI toolkit.

use std::future::Future;
use std::time::{Duration, Instant};

use gpui::{Modifiers, VisualTestContext};

use crate::node::Node;
use crate::timeout;

/// How long [`until`] waits before it fails, before
/// `AHJO_TEST_TIMEOUT_SCALE`.
pub const UNTIL: Duration = Duration::from_secs(30);

/// What a test's node thread started: the node, what the test reads from
/// it (`value`) and what to do once the node has stopped (`then`).
pub struct Started<T> {
    node: Node,
    value: T,
    after: Vec<Box<dyn FnOnce() + Send>>,
}

impl<T> Started<T> {
    pub fn new(node: Node, value: T) -> Started<T> {
        Started {
            node,
            value,
            after: Vec::new(),
        }
    }

    /// Runs `after` in the node's thread once the node has stopped, such as
    /// removing a folder the node was serving.
    pub fn then(mut self, after: impl FnOnce() + Send + 'static) -> Started<T> {
        self.after.push(Box::new(after));
        self
    }
}

/// A node serving from a thread of its own, with its own tokio runtime, so a
/// gpui test can drive an app against it. Reads as its `value` too, so a
/// test's fixture fields are `served.home`. Dropping it stops the node and
/// runs what [`Started::then`] named.
pub struct Served<T> {
    /// `http://<address>`.
    pub url: String,
    /// The node's id.
    pub id: String,
    /// What the setup gave the test.
    pub value: T,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// Runs `setup` in a thread of its own, on a runtime of its own, and returns
/// once it has started its node. A setup that panics fails the test with its
/// own message.
pub fn serve<T, Setup, Fut>(setup: Setup) -> Served<T>
where
    T: Send + 'static,
    Setup: FnOnce() -> Fut + Send + 'static,
    Fut: Future<Output = Started<T>>,
{
    let (ready, wait) = std::sync::mpsc::channel();
    let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
    let thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Runtime::new().expect("a tokio runtime");
        runtime.block_on(async move {
            let started = setup().await;
            let Started { node, value, after } = started;
            let _ = ready.send((node.url(), node.id(), value));
            // The test drops its `Served`, or ends without it.
            let _ = stopped.await;
            node.stop().await;
            for after in after {
                after();
            }
        });
    });
    match wait.recv() {
        Ok((url, id, value)) => Served {
            url,
            id,
            value,
            stop: Some(stop),
            thread: Some(thread),
        },
        Err(_) => match thread.join() {
            Err(panic) => std::panic::resume_unwind(panic),
            Ok(()) => panic!("the node's thread ended before its node started"),
        },
    }
}

impl<T> std::ops::Deref for Served<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> Drop for Served<T> {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let joined = thread.join();
            // A test already failing keeps its own message.
            if !std::thread::panicking() {
                joined.expect("the node's thread stopped cleanly");
            }
        }
    }
}

/// What a [`Door`] does with what comes to it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Way {
    Open,
    /// The node is out of reach, its links cut.
    Shut,
    /// Taken, and never answered.
    Hung,
    /// The node was upgraded past this app: its link is refused, and what it
    /// is asked over HTTP still done.
    Newer,
}

/// The way to a node from the app, which runs on whatever the door does and
/// answers at the same address once it opens again.
pub struct Door {
    pub url: String,
    way: tokio::sync::watch::Sender<Way>,
    /// What the app asked the node to do, each by its address.
    asked: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    _runtime: tokio::runtime::Runtime,
}
impl Door {
    /// A door of its own, open, to the node at `node`.
    pub fn to(node: &str) -> Door {
        let node = node.trim_start_matches("http://").to_owned();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (way, watched) = tokio::sync::watch::channel(Way::Open);
        let asked = std::sync::Arc::<std::sync::Mutex<Vec<String>>>::default();
        let heard = asked.clone();
        runtime.spawn(async move {
            while let Ok((mut from, _)) = listener.accept().await {
                let (node, mut watched) = (node.clone(), watched.clone());
                let heard = heard.clone();
                tokio::spawn(async move {
                    let way = *watched.borrow_and_update();
                    let pass = async {
                        match way {
                            Way::Shut => return,
                            Way::Hung => std::future::pending().await,
                            Way::Open | Way::Newer => {}
                        }
                        let Ok(mut to) = tokio::net::TcpStream::connect(node).await else {
                            return;
                        };
                        let ((mut asks, mut answers), (mut node, mut to)) =
                            (from.split(), to.split());
                        let said = async {
                            if way == Way::Open {
                                let _ = tokio::io::copy(&mut node, &mut answers).await;
                            } else {
                                as_newer(&mut node, &mut answers).await;
                            }
                        };
                        tokio::select! {
                            _ = hears(&mut asks, &mut to, &heard) => {}
                            _ = said => {}
                        }
                    };
                    tokio::select! {
                        _ = pass => {}
                        _ = watched.changed() => {}
                    }
                });
            }
        });
        Door {
            url,
            way,
            asked,
            _runtime: runtime,
        }
    }
    pub fn set(&self, way: Way) {
        self.way.send(way).unwrap();
    }
    /// Whether the app asked the node for `what`.
    pub fn was_asked(&self, what: &str) -> bool {
        self.asked.lock().unwrap().iter().any(|a| a.contains(what))
    }
}

/// Passes on what the app asks, and keeps the address of each thing done.
async fn hears(
    app: &mut (impl tokio::io::AsyncRead + Unpin),
    node: &mut (impl tokio::io::AsyncWrite + Unpin),
    heard: &std::sync::Mutex<Vec<String>>,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut buf = vec![0; 65536];
    while let Ok(n @ 1..) = app.read(&mut buf).await {
        let said = String::from_utf8_lossy(&buf[..n]);
        let done = said.lines().next().filter(|l| l.starts_with('P'));
        heard.lock().unwrap().extend(done.map(str::to_owned));
        if node.write_all(&buf[..n]).await.is_err() {
            return;
        }
    }
}

/// Passes on what a node says, its hello naming the next protocol.
async fn as_newer(
    node: &mut (impl tokio::io::AsyncRead + Unpin),
    app: &mut (impl tokio::io::AsyncWrite + Unpin),
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let said = |protocol: u32| format!("\"protocol\":{protocol}").into_bytes();
    let (own, next) = (said(ahjo_core::PROTOCOL), said(ahjo_core::PROTOCOL + 1));
    assert_eq!(own.len(), next.len());
    let mut buf = vec![0; 65536];
    while let Ok(n @ 1..) = node.read(&mut buf).await {
        if let Some(at) = buf[..n].windows(own.len()).position(|w| w == own) {
            buf[at..at + own.len()].copy_from_slice(&next);
        }
        if app.write_all(&buf[..n]).await.is_err() {
            return;
        }
    }
}

/// Waits until `ok` holds, letting the app run between looks, and fails
/// naming `what` after [`UNTIL`] (scaled). Each look delivers the window a
/// frame, as a platform does, so what animates (a panel sliding) moves on
/// in real time.
pub fn until(
    cx: &mut VisualTestContext,
    what: &str,
    mut ok: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + timeout(UNTIL);
    loop {
        cx.update(|window, cx| {
            if window.simulate_next_frame(cx) > 0 {
                window.refresh();
            }
        });
        cx.run_until_parked();
        if ok(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Clicks the middle of the element drawn with `selector` once it is on
/// screen and holds still (a panel may be sliding in).
pub fn click(cx: &mut VisualTestContext, selector: &str) {
    let at = held_still(cx, selector).center();
    let at = pointer(cx, at);
    cx.simulate_click(at, Modifiers::none());
}

/// A secondary click (the right button) in the middle of the element drawn
/// with `selector`, once it holds still: what opens its menu.
pub fn right_click(cx: &mut VisualTestContext, selector: &str) {
    let at = held_still(cx, selector).center();
    let at = pointer(cx, at);
    cx.simulate_mouse_down(at, gpui::MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, gpui::MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
}

/// What a person does with the pointer, aimed at an element drawn with a
/// debug selector.
pub enum Gesture<'a> {
    /// A left click in the element's middle.
    Click(&'a str),
    /// A left-button drag from the element's middle, moved by `(x, y)`.
    Drag(&'a str, f32, f32),
}

/// Does each gesture in turn within one turn of the app, so nothing the node
/// answers is taken in between: the way to land an action while a write is
/// in flight. The first gesture starts the write; the later ones happen
/// before its answer, as a person's quick second click does.
///
/// [`click`] lets the app run to rest after each click, which delivers the
/// node's answer first; this does not. Each gesture aims where its element
/// was drawn before the turn, and the window is not drawn again within it,
/// so a later gesture cannot reach through a menu an earlier one closed.
pub fn in_one_turn(cx: &mut VisualTestContext, gestures: &[Gesture]) {
    let strokes: Vec<_> = gestures
        .iter()
        .map(|gesture| {
            let (selector, by) = match gesture {
                Gesture::Click(selector) => (selector, None),
                Gesture::Drag(selector, x, y) => {
                    (selector, Some(gpui::point(gpui::px(*x), gpui::px(*y))))
                }
            };
            let from = bounds(cx, selector).expect(selector).center();
            let to = by.map(|by| pointer(cx, from + by));
            (pointer(cx, from), to)
        })
        .collect();
    cx.update(|window, cx| {
        for (from, to) in strokes {
            let button = gpui::MouseButton::Left;
            window.dispatch_event(
                gpui::PlatformInput::MouseDown(gpui::MouseDownEvent {
                    position: from,
                    modifiers: Modifiers::none(),
                    button,
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            if let Some(to) = to {
                window.dispatch_event(
                    gpui::PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position: to,
                        modifiers: Modifiers::none(),
                        pressed_button: Some(button),
                    }),
                    cx,
                );
            }
            window.dispatch_event(
                gpui::PlatformInput::MouseUp(gpui::MouseUpEvent {
                    position: to.unwrap_or(from),
                    modifiers: Modifiers::none(),
                    button,
                    click_count: 1,
                }),
                cx,
            );
        }
    });
    cx.run_until_parked();
}

/// Where the element drawn with `selector` is, once it is on screen and
/// stands in the same place over two frames.
pub fn held_still(cx: &mut VisualTestContext, selector: &str) -> gpui::Bounds<gpui::Pixels> {
    let mut at = None;
    let mut still = 0;
    until(cx, &format!("{selector} on screen, holding still"), |cx| {
        let now = bounds(cx, selector);
        still = match now.is_some() && std::mem::replace(&mut at, now) == now {
            true => still + 1,
            false => 0,
        };
        still >= 2
    });
    at.expect("on screen")
}

/// Where the platform reports a pointer over `at`: in its own pixels, the
/// window's times the app's zoom.
fn pointer(cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>) -> gpui::Point<gpui::Pixels> {
    let zoom = cx.update(|window, _| window.ui_scale());
    at.map(|v| v * zoom)
}

/// Where the element drawn with `selector` is, if it is on screen.
pub fn bounds(cx: &mut VisualTestContext, selector: &str) -> Option<gpui::Bounds<gpui::Pixels>> {
    // gpui keys its debug selectors by `&'static str`; a test's few leaked
    // names are freed when its process ends.
    cx.debug_bounds(Box::leak(selector.to_owned().into_boxed_str()))
}

/// What a tab not yet opened again says, where [`left_open`] wrote it.
pub const LEFT_TAB: &str = "left open";

/// Writes `app.json` in `dir` as an app closed with one panel open leaves it:
/// `tabs` in it, each its `page`, `name` and, where it has them, `place` and
/// `node`; the one at `shown` in front.
pub fn left_open(
    dir: &std::path::Path,
    mut tabs: Vec<serde_json::Value>,
    shown: usize,
) -> std::path::PathBuf {
    for tab in &mut tabs {
        tab["label"] = LEFT_TAB.into();
    }
    let parts = serde_json::json!([{ "share": 1.0, "shown": shown, "tabs": tabs }]);
    let panels = serde_json::json!({
        "last": 0,
        "is_open": true,
        "all": [{ "name": "Panel", "parts": parts }],
    });
    let path = dir.join("app.json");
    let file = serde_json::json!({ "panel_width": 500.0, "panels": panels });
    std::fs::write(&path, file.to_string()).expect("the settings");
    path
}
