//! A connection `ahjo install` made is said once, with an Undo, and is
//! switched in Settings: the shell against a testkit node, and a server of
//! Ahjo Brain with nothing in it.

use ahjo_app_kit::Host;
use ahjo_app_kit::connection::ConnectionList;
use ahjo_app_kit::frame::Status;
use ahjo_app_kit::hub::HubEvent;
use ahjo_app_shell::Shell;
use ahjo_core::NodeId;
use ahjo_node_kit::connection;
use ahjo_node_kit::product::{BRAIN, Instance, Server, serve};
use ahjo_testkit::app::{bounds, click, until};
use ahjo_testkit::node::Node;
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::json;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const SAID: &str = "Ahjo Brain found and connected. You can turn it off in Settings.";

fn status(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> Option<String> {
    shell.read_with(cx, |s, cx| {
        let frame = s.hub().read(cx).frame.read(cx);
        frame.status_shown().map(|said| said.text.clone())
    })
}

fn open(
    url: String,
    settings: PathBuf,
    cx: &mut TestAppContext,
) -> (Entity<Shell>, &mut VisualTestContext) {
    cx.update(ahjo_app_shell::prepare);
    cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[], Some(url), Some(settings), window, cx)
    })
}

/// Another start says nothing of a connection that works.
fn is_quiet(node: &Node, settings: PathBuf, cx: &mut TestAppContext) {
    let (shell, cx) = open(node.url(), settings, cx);
    click(cx, "settings-group-node");
    until(cx, "it said to work", |cx| {
        bounds(cx, "connection-0-working").is_some()
    });
    assert_eq!(status(&shell, cx), None, "said once");
}

/// A server of the brain `main` this machine's config folder names.
async fn brain(home: &Path) -> Server {
    let folder = home.join(".config/ahjo/brain");
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("main.toml");
    if !file.exists() {
        let data = home.join("brain");
        // A free port, taken as it listens: one chosen here and let go could
        // be another test's by then.
        let text = format!("[server]\ndata = {data:?}\nlisten = \"127.0.0.1:0\"\n");
        std::fs::write(&file, text).unwrap();
    }
    let main = Instance::find(BRAIN, Some("main")).expect("the brain's file");
    serve(&main, &[]).await.expect("the brain starts")
}

#[gpui::test]
fn a_connection_is_said_once_with_an_undo_and_switched_in_settings(cx: &mut TestAppContext) {
    let rt = tokio::runtime::Runtime::new().expect("a runtime");
    let home = ahjo_testkit::fresh_dir("ahjo-app-connections");
    let settings = home.join("app.json");
    let node = rt
        .block_on(Node::start_at_home(home.clone(), &[], ""))
        .expect("the node starts");
    let server = rt.block_on(brain(&home));
    // As ahjo install offers it.
    let offer = json!({"product": "brain", "instance": "main"});
    let made = rt.block_on(node.call("connection_create", offer)).unwrap();
    assert_eq!(made["connected"], true, "{made}");
    let on = |node: &Node| connection::read(node.dir(), BRAIN).unwrap().unwrap().on;
    let is_on = || on(&node);
    cx.executor().allow_parking();
    {
        // Other words cover it, and it is said again when they go; closed
        // then, it stays told.
        let file = home.join("closed.json");
        let (shell, cx) = open(node.url(), file.clone(), cx);
        until(cx, "the notice", |cx| {
            status(&shell, cx).as_deref() == Some(SAID)
        });
        let hub = shell.read_with(cx, |s, _| s.hub().clone());
        let frame = hub.read_with(cx, |hub, _| hub.frame.clone());
        let other = Status::failure("The lamp is out.");
        let at = other.at;
        frame.update(cx, |f, cx| f.report(other, cx));
        cx.run_until_parked();
        assert_eq!(status(&shell, cx).unwrap(), "The lamp is out.");
        frame.update(cx, |f, cx| f.withdraw(at, cx));
        cx.run_until_parked();
        assert_eq!(status(&shell, cx).unwrap(), SAID, "said again");
        let at = frame.read_with(cx, |f, _| f.status_shown().unwrap().at);
        frame.update(cx, |f, cx| f.withdraw(at, cx));
        cx.run_until_parked();
        assert_eq!(status(&shell, cx), None);
        hub.update(cx, |hub, cx| hub.save_now(cx)).unwrap();
        is_quiet(&node, file, cx);
        assert!(is_on());
    }
    {
        // The app goes to another node: the first one's notice goes with it,
        // and its Undo, pressed as it went, does not turn off the other's.
        let other = (rt.block_on(Node::start_at_home(home.clone(), &[], ""))).unwrap();
        let offer = json!({"product": "brain", "instance": "main"});
        rt.block_on(other.call("connection_create", offer)).unwrap();
        let (shell, cx) = open(node.url(), home.join("moved.json"), cx);
        let (hub, frame) = shell.read_with(cx, |s, cx| {
            (s.hub().clone(), s.hub().read(cx).frame.clone())
        });
        let shown = |cx: &mut VisualTestContext| {
            frame.read_with(cx, |f, _| {
                f.status_shown().map(|s| (s.at, s.action.clone()))
            })
        };
        until(cx, "the notice", |cx| shown(cx).is_some());
        let (first, undo) = shown(cx).unwrap();
        let left = hub.read_with(cx, |hub, _| hub.fleet.here_id().map(NodeId::from));
        let left = left.expect("its hello");
        let gone = Rc::new(RefCell::new(vec![]));
        let heard = gone.clone();
        let _hears = cx.update(|_, cx| {
            cx.subscribe(&hub, move |_, e: &HubEvent, _| {
                if let HubEvent::Link { node, state: None } = e {
                    heard.borrow_mut().push(node.clone());
                }
            })
        });
        // A call for the first node, asked before the other says hello, is
        // not answered by the other as its own (ahjo-ju9m).
        hub.update(cx, |hub, cx| {
            hub.settings.node = other.url();
            hub.connect(cx);
        });
        let host = Host::new(&hub);
        let call = cx.update(|_, cx| host.call(left.clone(), ConnectionList {}, cx));
        cx.run_until_parked();
        assert_eq!(*gone.borrow(), [left], "the pages hear it went");
        let answer = Rc::new(RefCell::new(None));
        let kept = answer.clone();
        cx.update(|_, cx| cx.spawn(async move |_| *kept.borrow_mut() = Some(call.await)))
            .detach();
        until(cx, "the call's end", |_| answer.borrow().is_some());
        assert!(answer.borrow().as_ref().unwrap().is_err(), "misdelivered");
        until(cx, "the other node's own notice", |cx| {
            shown(cx).is_some_and(|(at, _)| at != first)
        });
        assert_eq!(status(&shell, cx).unwrap(), SAID);
        cx.update(|window, cx| (undo.unwrap().1)(window, cx));
        until(cx, "that it did not reach the first node", |cx| {
            status(&shell, cx).is_some_and(|said| said.starts_with("Ahjo Brain was not turned off"))
        });
        assert!(on(&other) && is_on());
        rt.block_on(other.stop());
    }
    {
        let (shell, cx) = open(node.url(), settings.clone(), cx);
        until(cx, "the notice", |cx| status(&shell, cx).is_some());
        assert_eq!(status(&shell, cx).unwrap(), SAID);
        let undo = shell.read_with(cx, |s, cx| {
            let frame = s.hub().read(cx).frame.read(cx);
            frame.status_shown().unwrap().action.clone().unwrap()
        });
        assert_eq!(undo.0, "Undo");
        cx.update(|window, cx| (undo.1)(window, cx));
        until(cx, "it off", |_| !is_on());
        assert_eq!(status(&shell, cx), None);

        // In Settings it is off; three quick turns end where the last left it.
        click(cx, "settings-group-node");
        until(cx, "it said to be off", |cx| {
            bounds(cx, "connection-0-off").is_some()
        });
        for _ in 0..3 {
            click(cx, "connection-0");
        }
        until(cx, "it said to work", |cx| {
            bounds(cx, "connection-0-working").is_some()
        });
        assert!(is_on());
        assert_eq!(status(&shell, cx), None, "no news to who turned it on");

        // With the Brain stopped, its line says why and keeps the switch.
        rt.block_on(server.stop()).unwrap();
        let hub = shell.read_with(cx, |s, _| s.hub().clone());
        click(cx, "connection-0");
        until(cx, "it off again", |_| !is_on());
        click(cx, "connection-0");
        until(cx, "it on again", |_| is_on());
        until(cx, "why it does not work", |cx| {
            bounds(cx, "connection-0-failing").is_some()
        });
        hub.update(cx, |hub, cx| hub.save_now(cx)).unwrap();
    }

    // Another start says nothing: the user knows of it.
    let server = rt.block_on(brain(&home));
    is_quiet(&node, settings, cx);
    rt.block_on(server.stop()).unwrap();
    rt.block_on(node.stop());
    let _ = std::fs::remove_dir_all(&home);
}
