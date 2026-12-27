//! The nodes recover by themselves (#163) and one apart from another: each
//! is killed and started again on its address, and its link comes back
//! without the user asking, the away node named meanwhile by the hello it
//! gave last. The nodes are fakes on loopback that speak the hello and one
//! area's frame; a killed fake drops every socket it held.

use super::{Dial, Fleet};
use crate::link::client::{LinkState, Notice};
use crate::link::socket::{Event, Net};
use ahjo_core::{Hello, PROTOCOL};
use futures_util::{SinkExt, StreamExt};
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tokio::net::TcpListener;
use tokio::task::{JoinHandle, JoinSet};
use tokio_tungstenite::tungstenite::Message;

/// A frame of an area's, which each fake sends once a socket opens.
const SESSIONS: u8 = 0x01;

/// One fake node: its id, and where it listens.
struct Fake {
    node: &'static str,
    address: SocketAddr,
    rt: tokio::runtime::Handle,
    task: Option<JoinHandle<()>>,
}

impl Fake {
    /// Listens on a free loopback port.
    fn start(rt: &tokio::runtime::Handle, node: &'static str) -> Fake {
        let listener = rt
            .block_on(TcpListener::bind("127.0.0.1:0"))
            .expect("bind a fake node");
        let mut f = Fake {
            address: listener.local_addr().unwrap(),
            node,
            rt: rt.clone(),
            task: None,
        };
        f.serve(listener);
        f
    }

    /// Starts again where it listened before.
    fn restart(&mut self) {
        let listener = self
            .rt
            .block_on(TcpListener::bind(self.address))
            .expect("bind the fake node again");
        self.serve(listener);
    }

    /// Kills it: the listener and every socket it held go at once.
    fn stop(&mut self) {
        if let Some(t) = self.task.take() {
            t.abort();
            let _ = self.rt.block_on(t);
        }
    }

    fn serve(&mut self, listener: TcpListener) {
        let node = self.node;
        self.task = Some(self.rt.spawn(async move {
            // Dropped with the task, so a kill takes every socket with it.
            let mut sockets = JoinSet::new();
            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    return;
                };
                sockets.spawn(socket(stream, node));
            }
        }));
    }

    fn dial(&self) -> Dial {
        Dial {
            address: self.address.to_string(),
            node: None,
        }
    }
}

impl Drop for Fake {
    fn drop(&mut self) {
        self.stop();
    }
}

async fn socket(stream: tokio::net::TcpStream, node: &'static str) {
    let Ok(mut ws) = tokio_tungstenite::accept_async(stream).await else {
        return;
    };
    let hello = Hello {
        node: node.into(),
        device: "rig".into(),
        environment: "linux".into(),
        version: "test".into(),
        protocol: PROTOCOL,
        off: vec![],
        closed: vec![],
    };
    let sessions = [&[SESSIONS], &b"[]"[..]].concat();
    for frame in [hello.encode(), sessions] {
        if ws.send(Message::Binary(frame.into())).await.is_err() {
            return;
        }
    }
    while let Some(Ok(_)) = ws.next().await {}
}

/// The app's fleet, fed its events here as the shell would feed them.
struct App {
    fleet: Fleet,
    events: async_channel::Receiver<Event>,
    /// The nodes whose area frame was heard.
    heard: Vec<String>,
}

impl App {
    fn new(dials: &[Dial]) -> App {
        let (tx, events) = async_channel::unbounded();
        let mut fleet = Fleet::new(Net::start(), tx);
        fleet.follow(dials);
        App {
            fleet,
            events,
            heard: vec![],
        }
    }

    /// Hands every event to the fleet until `done` holds; nothing is
    /// dialled by hand.
    fn until(&mut self, what: &str, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done(self) {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            match self.events.try_recv() {
                Ok(ev) => {
                    for (node, n) in self.fleet.handle(ev) {
                        if let Notice::Frame { .. } = n {
                            self.heard.push(node);
                        }
                    }
                }
                Err(_) => std::thread::sleep(Duration::from_millis(10)),
            }
        }
    }

    fn state(&self, node: &str) -> Option<LinkState> {
        self.fleet.get(node).map(|c| c.state)
    }

    fn live(&self, node: &str) -> bool {
        self.state(node) == Some(LinkState::Open)
    }
}

#[test]
fn each_node_goes_and_comes_back_without_the_other() {
    let rt = Net::start().runtime().clone();
    let (mut a, mut b) = (Fake::start(&rt, "a"), Fake::start(&rt, "b"));
    let mut app = App::new(&[a.dial(), b.dial()]);
    app.until("both nodes live", |app| app.live("a") && app.live("b"));

    b.stop();
    app.until("the second lost", |app| {
        app.state("b") == Some(LinkState::Lost)
    });
    assert!(app.live("a"), "the first stays");
    let away = app.fleet.get("b").and_then(|c| c.hello.as_ref());
    assert_eq!(away.map(|h| h.device.as_str()), Some("rig"));
    b.restart();
    app.until("the second back", |app| app.live("b"));

    a.stop();
    app.until("the first lost", |app| {
        app.state("a") == Some(LinkState::Lost)
    });
    assert!(app.live("b"), "the second stays");
    assert_eq!(app.fleet.here_id().as_deref(), Some("a"), "still the first");
    app.heard.clear();
    a.restart();
    app.until("the first back, its frames with it", |app| {
        app.live("a") && app.heard.contains(&"a".to_string())
    });
}

#[test]
fn following_other_nodes_keeps_the_links_that_stay() {
    let rt = Net::start().runtime().clone();
    let (a, b) = (Fake::start(&rt, "a"), Fake::start(&rt, "b"));
    let mut app = App::new(&[a.dial()]);
    app.until("the first live", |app| app.live("a"));
    let link = app.fleet.here().link_id();

    app.fleet.follow(&[b.dial(), a.dial()]);
    assert!(app.live("a"), "its link was not dialled again");
    assert_eq!(app.fleet.get("a").unwrap().link_id(), link);
    // The app named the old node as the one here until the new one said
    // hello, so a call meant for the old one went to the new one (ahjo-ju9m).
    assert_eq!(app.fleet.here_id(), None);
    app.until("the added one live", |app| app.live("b"));
    assert_eq!(app.fleet.here_id().as_deref(), Some("b"));

    app.fleet.follow(&[b.dial()]);
    assert!(app.fleet.get("a").is_none(), "no longer followed");
}

#[test]
fn a_node_that_is_away_from_the_start_has_the_name_it_had() {
    let rt = Net::start().runtime().clone();
    let mut a = Fake::start(&rt, "a");
    a.stop();
    let mut app = App::new(&[Dial {
        node: Some("a".into()),
        ..a.dial()
    }]);
    app.until("lost", |app| app.state("a") == Some(LinkState::Lost));
    // Another node answers there now.
    a.node = "new";
    a.restart();
    app.until("the new one live", |app| app.live("new"));
    assert!(app.fleet.get("a").is_none());
}

#[test]
fn one_node_at_two_addresses_is_followed_once() {
    let rt = Net::start().runtime().clone();
    let a = Fake::start(&rt, "a");
    let again = Dial {
        address: format!("http://{}", a.address),
        node: None,
    };
    let mut app = App::new(&[a.dial(), again]);
    let refused = |app: &App| {
        let refused = |c: &&crate::link::client::Client| c.state == LinkState::Refused;
        (app.fleet.clients().iter())
            .find(refused)
            .and_then(|c| c.reason.clone())
    };
    app.until("one refused", |app| app.live("a") && refused(app).is_some());
    let why = refused(&app).unwrap();
    assert!(why.contains("already connected"), "{why}");

    // Without the one that is connected, the other is dialled again.
    let left = (app.fleet.clients().iter())
        .find(|c| c.state == LinkState::Refused)
        .map(|c| c.base.clone());
    app.fleet.follow(&[Dial {
        address: left.unwrap(),
        node: None,
    }]);
    app.until("the other live", |app| app.live("a"));
}

#[test]
fn a_node_that_moved_is_reached_where_it_answers_now() {
    let rt = Net::start().runtime().clone();
    let (mut old, mut new) = (Fake::start(&rt, "a"), Fake::start(&rt, "a"));
    new.stop();
    let mut app = App::new(&[old.dial(), new.dial()]);
    app.until("live at the first address", |app| app.live("a"));
    old.stop();
    app.until("lost", |app| app.state("a") == Some(LinkState::Lost));
    new.restart();
    app.until("live at the second", |app| app.live("a"));
    let at = app.fleet.get("a").unwrap().base.clone();
    assert_eq!(at, new.address.to_string());
}
