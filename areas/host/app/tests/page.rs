//! Both host pages render data from a testkit node: Machine its readings,
//! Processes what a fake systemctl says runs and what a fake journalctl
//! says failed.
#![cfg(unix)]
use ahjo_app_kit::link::client::LinkState;
use ahjo_testkit::app::{Served, Started, click, serve, until};
use ahjo_testkit::node::Node;
use ahjo_testkit::tmux::{stubbed_path, write_script};
use gpui::TestAppContext;

/// A systemctl that knows one running service of the user's and none of
/// the system's, and refuses every action: no real manager is reached.
const SYSTEMCTL: &str = r#"#!/bin/sh
if [ "$1" != --user ]; then echo '[]'; exit 0; fi
shift
case "$1" in
list-unit-files) echo '[{"unit_file":"fixture.service","state":"enabled","preset":null}]' ;;
list-units) echo '[]' ;;
show) printf 'Id=fixture.service\nDescription=Fixture service\nLoadState=loaded\nActiveState=active\nSubState=running\nResult=success\nMemoryCurrent=24000000\nFragmentPath=/etc/systemd/user/fixture.service\nUnitFileState=enabled\nTransient=no\n' ;;
*) echo "refused" >&2; exit 1 ;;
esac
"#;

/// A journalctl whose user journal holds one failure of the fixture an
/// hour ago, and whose system journal may not be read: no real journal is.
const JOURNALCTL: &str = r#"#!/bin/sh
if [ "$1" != --user ]; then
  echo 'No journal files were opened due to insufficient permissions.' >&2
  exit 1
fi
at=$(( ($(date +%s) - 3600) * 1000000 ))
for a; do
  case "$a" in
  --list-boots) echo '[]'; exit 0 ;;
  MESSAGE_ID=d9b373ed55a64feb8242e02dbe79a49c)
    printf '{"__CURSOR":"c1","__REALTIME_TIMESTAMP":"%s","MESSAGE_ID":"d9b373ed55a64feb8242e02dbe79a49c","USER_UNIT":"fixture.service","USER_INVOCATION_ID":"r1","UNIT_RESULT":"exit-code","MESSAGE":"fixture.service: Failed with result exit-code.","_SYSTEMD_USER_UNIT":"init.scope","_COMM":"systemd"}\n' "$at"
    exit 0 ;;
  esac
done
"#;

fn start() -> Served<()> {
    let fakes = ahjo_testkit::fresh_dir("ahjo-host-page-fakes");
    write_script(&fakes.join("systemctl"), SYSTEMCTL);
    write_script(&fakes.join("journalctl"), JOURNALCTL);
    // No private workspace, and no boot check: nothing of the machine's own.
    std::fs::write(fakes.join("private.json"), r#"{"roots":[]}"#).unwrap();
    let config = format!(
        "[host]\nsetup = \"\"\nprivate_workspaces = {:?}\nboot_check = {:?}\n",
        fakes.join("private.json").display().to_string(),
        fakes.join("boot-check.txt").display().to_string(),
    );
    // SAFETY: nextest runs each test in a process of its own.
    unsafe { std::env::set_var("PATH", stubbed_path(&fakes)) };
    serve(move || async move {
        let node = Node::start(&[ahjo_host::LISTING], &config).await.unwrap();
        Started::new(node, ())
    })
}

#[gpui::test]
fn readings_and_processes_render_node_data(cx: &mut TestAppContext) {
    let running = start();
    let dir = ahjo_testkit::fresh_dir("ahjo-host-page");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, settings) = (running.url.clone(), dir.join("app.json"));
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_host_app::build_processes, ahjo_host_app::build],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    until(cx, "the node link", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    let row =
        Box::leak(format!("process-row-{}-user/fixture.service", running.id).into_boxed_str());
    until(cx, "the fixture service", |cx| {
        cx.debug_bounds(row).is_some()
            && cx
                .debug_bounds("processes-counts-1 running · 0 failed")
                .is_some()
    });
    assert!(cx.debug_bounds("processes-card-Owner not known").is_some());

    // Beside them, what failed: its card says what happened, and its
    // kind's flag keeps that kind alone.
    let event = "event-row-journal:c1";
    until(cx, "the fixture's failure", |cx| {
        cx.debug_bounds(event).is_some()
    });
    click(cx, "event-kind-journal:c1");
    until(cx, "only failures", |cx| {
        cx.debug_bounds("events-kind-kept-failure").is_some()
    });
    assert!(cx.debug_bounds(event).is_some(), "the failure stays");
    click(cx, event);
    until(cx, "the event's card", |cx| {
        cx.debug_bounds("event-card-title").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "the card put away", |cx| {
        cx.debug_bounds("event-card-title").is_none()
    });
    click(cx, "tab-host");
    until(cx, "a host reading", |cx| cx.debug_bounds("load").is_some());
    let _ = std::fs::remove_dir_all(dir);
}
