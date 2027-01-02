//! What the app says of a request a device did not answer.

use ahjo_app_kit::Host;
use ahjo_app_kit::frame::Status;
use ahjo_app_kit::host::{Answer, Request};
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_shell::Shell;
use ahjo_core::unanswered::{NotConfirmed, UNANSWERED, UNREACHABLE};
use ahjo_core::{Error, NodeId, TypedCommand};
use ahjo_testkit::app::{Door, Started, Way, serve, until};
use ahjo_testkit::node::Node;
use gpui::{Entity, TestAppContext, VisualTestContext};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

/// A command that waits a second for its answer.
#[derive(serde::Serialize, serde::Deserialize)]
struct Toy {}
impl TypedCommand for Toy {
    const NAME: &'static str = "toy";
    const TIMEOUT: Option<Duration> = Some(Duration::from_secs(1));
    type Output = ();
}

/// The app at a door to a node called laptop.
fn at_a_laptop<'a>(
    door: &Door,
    id: &str,
    dir: &std::path::Path,
    cx: &'a mut TestAppContext,
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    let settings = dir.join("app.json");
    let saved = serde_json::json!({
        "node": door.url,
        "nodes": {id: {"name": "laptop", "device": "x", "environment": "linux", "address": door.url}},
    });
    std::fs::write(&settings, saved.to_string()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[], None, Some(settings), window, cx)
    })
}

/// Offline, silent and refusing its link are three things: each is asked, and
/// the words name the device (ahjo-s8on4.2).
#[gpui::test]
fn a_request_that_fails_says_which_device_and_what_is_wrong(cx: &mut TestAppContext) {
    let node = serve(|| async { Started::new(Node::start(&[], "").await.unwrap(), ()) });
    let door = Door::to(&node.url);
    door.set(Way::Hung);
    let dir = ahjo_testkit::fresh_dir("ahjo-app-offline");
    let (shell, cx) = at_a_laptop(&door, &node.id, &dir, cx);
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()));
    let id = NodeId(node.id.clone());
    let ask = |within: u64, cx: &mut VisualTestContext| -> Result<Answer, Error> {
        let request = Request::get(id.clone(), "/api/health").within(Duration::from_secs(within));
        let asked = cx.update(|_, cx| host.request(request, cx));
        cx.foreground_executor().block_test(asked)
    };
    let troubled = |cx: &mut VisualTestContext, word: Option<&str>| {
        until(cx, "the device's state", |cx| {
            let followed = cx.update(|_, cx| host.followed(cx));
            followed.iter().any(|n| n.trouble.map(|t| t.word()) == word)
        });
    };
    let silent = ask(1, cx).unwrap_err();
    assert_eq!(silent.code, UNREACHABLE);
    assert_eq!(silent.message, "laptop did not answer: it took over 1 s");

    // A change may have been done all the same, and says so; the same
    // command asked as a read does not (ahjo-y9tqk).
    let asked = cx.update(|_, cx| host.call(id.clone(), Toy {}, cx));
    let read = cx.foreground_executor().block_test(asked).unwrap_err();
    assert_eq!(read.code, UNANSWERED);
    assert_eq!(read.message, "laptop did not answer: it took over 1 s");
    let changed = |id: &NodeId, cx: &mut VisualTestContext| -> NotConfirmed {
        let asked = cx.update(|_, cx| host.change(id.clone(), Toy {}, cx));
        cx.foreground_executor().block_test(asked).unwrap_err()
    };
    assert_eq!(
        changed(&id, cx).said("Not saved"),
        "laptop did not answer: it took over 1 s. \
         It may have been saved: look before you do it again."
    );
    // What went nowhere was not done.
    assert_eq!(
        changed(&NodeId("gone".into()), cx).said("Not saved"),
        "Not saved: Ahjo is not connected to that node."
    );

    door.set(Way::Shut);
    troubled(cx, Some("offline"));
    let offline = ask(5, cx).unwrap_err();
    assert_eq!(offline.code, UNREACHABLE);
    assert_eq!(offline.message, "laptop is offline");

    door.set(Way::Newer);
    shell.update(cx, |s, cx| s.hub().update(cx, |hub, cx| hub.redial(cx)));
    troubled(cx, Some("refused"));
    assert!(ask(5, cx).unwrap().ok(), "asked all the same");
    drop(node);
    std::fs::remove_dir_all(dir).unwrap();
}

/// What the user has to look at stays while the link goes and comes back,
/// which passes beside it; with nothing to look at, the link has the line
/// (ahjo-y9tqk).
#[gpui::test]
fn a_link_that_goes_and_comes_back_leaves_what_failed(cx: &mut TestAppContext) {
    let node = serve(|| async { Started::new(Node::start(&[], "").await.unwrap(), ()) });
    let door = Door::to(&node.url);
    let dir = ahjo_testkit::fresh_dir("ahjo-app-link-words");
    let (shell, cx) = at_a_laptop(&door, &node.id, &dir, cx);
    let hub = shell.read_with(cx, |s, _| s.hub().clone());
    let becomes = |way: Way, state: LinkState, cx: &mut VisualTestContext| {
        door.set(way);
        hub.update(cx, |hub, cx| hub.redial(cx));
        until(cx, &format!("{state:?}"), |cx| {
            hub.read_with(cx, |hub, _| hub.fleet.here().state == state)
        });
    };
    // A toast fades on a clock that the test does not wait for.
    let toasts = Rc::new(RefCell::new(Vec::<String>::new()));
    let frame = hub.read_with(cx, |hub, _| hub.frame.clone());
    let _heard = cx.update(|_, cx| {
        let toasts = toasts.clone();
        cx.observe(&frame, move |frame, cx| {
            toasts
                .borrow_mut()
                .extend(frame.read(cx).toast.as_ref().map(|t| t.text.clone()))
        })
    });
    let said = |cx: &mut VisualTestContext| {
        let status = frame.read_with(cx, |frame, _| {
            frame.status_shown().map(|said| said.text.clone())
        });
        (status, toasts.borrow_mut().pop())
    };
    let begins = |said: Option<String>, words: &str| said.is_some_and(|s| s.starts_with(words));

    until(cx, "the link", |cx| {
        hub.read_with(cx, |hub, _| hub.fleet.here().state == LinkState::Open)
    });
    let doubt = Some("It may have been saved: look before you do it again.".to_string());
    hub.update(cx, |hub, cx| {
        hub.report(Status::failure(doubt.clone().unwrap()), cx)
    });
    becomes(Way::Shut, LinkState::Lost, cx);
    let (status, toast) = said(cx);
    assert_eq!(status, doubt);
    assert!(begins(toast, "laptop offline since "));
    becomes(Way::Open, LinkState::Open, cx);
    let (status, toast) = said(cx);
    assert_eq!(status, doubt);
    assert!(begins(toast, "Connected to laptop"));
    becomes(Way::Newer, LinkState::Refused, cx);
    assert_eq!(said(cx).0, doubt);

    // Closed by the user, it is the link's turn, whose own failure goes
    // once it is over.
    hub.update(cx, |hub, cx| {
        hub.frame.update(cx, |frame, _| frame.status = None)
    });
    becomes(Way::Open, LinkState::Open, cx);
    becomes(Way::Newer, LinkState::Refused, cx);
    let refused = hub.read_with(cx, |hub, cx| {
        let status = hub.frame.read(cx).status.as_ref();
        status.is_some_and(|s| s.failure && s.action.is_some())
    });
    assert!(refused, "why the link was refused");
    becomes(Way::Open, LinkState::Open, cx);
    assert!(begins(said(cx).0, "Connected to laptop"));
    becomes(Way::Shut, LinkState::Lost, cx);
    assert!(begins(said(cx).0, "laptop offline since "));
    drop(node);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A change that only the link failed is red while its device is away, and
/// goes when that device is back, not another (ahjo-y9tqk).
#[gpui::test]
fn what_only_the_link_failed_goes_as_its_device_returns(cx: &mut TestAppContext) {
    let start = || serve(|| async { Started::new(Node::start(&[], "").await.unwrap(), ()) });
    let nodes = [start(), start()];
    let doors = [Door::to(&nodes[0].url), Door::to(&nodes[1].url)];
    let dir = ahjo_testkit::fresh_dir("ahjo-app-link-failed");
    let settings = dir.join("app.json");
    let mut saved = serde_json::json!({"node": doors[0].url, "others": [doors[1].url]});
    for (node, name) in nodes.iter().zip(["laptop", "desk"]) {
        saved["nodes"][&node.id] =
            serde_json::json!({"name": name, "device": name, "environment": "linux"});
    }
    std::fs::write(&settings, saved.to_string()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[], None, Some(settings), window, cx)
    });
    let hub = shell.read_with(cx, |s, _| s.hub().clone());
    let host = Host::new(&hub);
    let ids = [0, 1].map(|i: usize| NodeId(nodes[i].id.clone()));
    let becomes = |which: usize, way: Option<Way>, state: LinkState, cx: &mut VisualTestContext| {
        if let Some(way) = way {
            doors[which].set(way);
            hub.update(cx, |hub, cx| hub.redial(cx));
        }
        until(cx, &format!("{which} {state:?}"), |cx| {
            cx.update(|_, cx| host.link(&ids[which], cx)) == Some(state)
        });
    };
    let said = |cx: &mut VisualTestContext| {
        hub.read_with(cx, |hub, cx| {
            let said = hub.frame.read(cx).status_shown();
            said.map_or_else(String::new, |said| said.text.clone())
        })
    };
    for which in [0, 1] {
        becomes(which, None, LinkState::Open, cx);
    }
    for (which, name) in [(0, "laptop"), (1, "desk")] {
        let other = 1 - which;
        becomes(other, Some(Way::Shut), LinkState::Lost, cx);
        becomes(which, Some(Way::Shut), LinkState::Lost, cx);
        // The door takes a request and cuts it, which is a doubt; nothing
        // takes one at a device that is off.
        let why = Error::new(UNREACHABLE, format!("{name} is offline"));
        let why = NotConfirmed::from(why);
        let status = Status::not_confirmed("The hook was not changed", &why, &ids[which]);
        hub.update(cx, |hub, cx| hub.report(status, cx));
        let failed = format!("The hook was not changed: {name} is offline");
        becomes(other, Some(Way::Open), LinkState::Open, cx);
        assert_eq!(said(cx), failed);
        becomes(which, Some(Way::Open), LinkState::Open, cx);
        assert_ne!(said(cx), failed);
    }
    // A link may still look open when nothing reaches its device any more:
    // what another device does then takes nothing back.
    let why = NotConfirmed::from(Error::new(UNREACHABLE, "laptop is offline"));
    let status = Status::not_confirmed("The hook was not changed", &why, &ids[0]);
    hub.update(cx, |hub, cx| hub.report(status, cx));
    becomes(1, Some(Way::Shut), LinkState::Lost, cx);
    becomes(1, Some(Way::Open), LinkState::Open, cx);
    assert_eq!(said(cx), "The hook was not changed: laptop is offline");
    drop(nodes);
    std::fs::remove_dir_all(dir).unwrap();
}
