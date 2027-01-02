//! What the app says of a request a device did not answer.

use ahjo_app_kit::Host;
use ahjo_app_kit::host::{Answer, Request};
use ahjo_core::unanswered::{NotConfirmed, UNANSWERED, UNREACHABLE};
use ahjo_core::{Error, NodeId, TypedCommand};
use ahjo_testkit::app::{Door, Started, Way, serve, until};
use ahjo_testkit::node::Node;
use gpui::{TestAppContext, VisualTestContext};
use std::time::Duration;

/// A command that waits a second for its answer.
#[derive(serde::Serialize, serde::Deserialize)]
struct Toy {}
impl TypedCommand for Toy {
    const NAME: &'static str = "toy";
    const TIMEOUT: Option<Duration> = Some(Duration::from_secs(1));
    type Output = ();
}

/// Offline, silent and refusing its link are three things: each is asked, and
/// the words name the device (ahjo-s8on4.2).
#[gpui::test]
fn a_request_that_fails_says_which_device_and_what_is_wrong(cx: &mut TestAppContext) {
    let node = serve(|| async { Started::new(Node::start(&[], "").await.unwrap(), ()) });
    let door = Door::to(&node.url);
    door.set(Way::Hung);
    let dir = ahjo_testkit::fresh_dir("ahjo-app-offline");
    let settings = dir.join("app.json");
    let saved = serde_json::json!({
        "node": door.url,
        "nodes": {&node.id: {"name": "laptop", "device": "x", "environment": "linux", "address": door.url}},
    });
    std::fs::write(&settings, saved.to_string()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[], None, Some(settings), window, cx)
    });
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
         It may have been done all the same: look before you do it again."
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
