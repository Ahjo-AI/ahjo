//! A connection `ahjo install` made is said once, with an Undo, and is
//! switched in Settings: the shell against a testkit node, and a server of
//! Ahjo Brain with nothing in it.

use ahjo_app_kit::frame::Status;
use ahjo_app_shell::Shell;
use ahjo_node_kit::connection;
use ahjo_node_kit::product::{BRAIN, Instance, Server, serve};
use ahjo_testkit::app::{bounds, click, until};
use ahjo_testkit::node::Node;
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::json;
use std::path::{Path, PathBuf};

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
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let at = free.local_addr().unwrap();
        let data = home.join("brain");
        let text = format!("[server]\ndata = {data:?}\nlisten = \"{at}\"\n");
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
    let is_on = || connection::read(node.dir(), BRAIN).unwrap().unwrap().on;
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
        hub.update(cx, |hub, _| hub.save_now()).unwrap();
        is_quiet(&node, file, cx);
        assert!(is_on());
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
        hub.update(cx, |hub, _| hub.save_now()).unwrap();
    }

    // Another start says nothing: the user knows of it.
    let server = rt.block_on(brain(&home));
    is_quiet(&node, settings, cx);
    rt.block_on(server.stop()).unwrap();
    rt.block_on(node.stop());
    let _ = std::fs::remove_dir_all(&home);
}
