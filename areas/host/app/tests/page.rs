//! Both host pages render data from a testkit node: Machine its readings,
//! Processes what a fake systemctl says runs and what a fake journalctl
//! says failed, and an event's card hands Send and Report to the pages
//! that answer them.
#![cfg(unix)]
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::{Ask, Host, Mounted, Page, ask::Answers, mount};
use ahjo_testkit::app::{Served, Started, click, serve, until};
use ahjo_testkit::node::Node;
use ahjo_testkit::tmux::{stubbed_path, write_script};
use gpui::{App, Context, IntoElement, Render, TestAppContext, Window, div};
use std::sync::{Arc, Mutex};

/// What the toy page was asked, in this test's app.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<Ask>>>);
impl gpui::Global for Asked {}

/// Stands in for Terminals and Issues: it answers Send and Report and
/// keeps what it was asked.
struct Toy(Asked);
impl Render for Toy {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}
impl Page for Toy {
    const ID: &'static str = "toy";
    const TITLE: &'static str = "Toy";
    const ANSWERS: &'static [Answers] = &[Answers::Send, Answers::Report];
    fn answer(&mut self, ask: Ask, _: &'static str, _: &mut Window, _: &mut Context<Self>) {
        self.0.0.lock().unwrap().push(ask);
    }
}
fn toy(host: Host, window: &mut Window, cx: &mut App) -> Mounted {
    let asked = cx.global::<Asked>().clone();
    mount(host, window, cx, |_, _, _| Toy(asked))
}

/// A systemctl that knows one running service of the user's and none of
/// the system's, says of any other unit only that it is not found, and
/// refuses every action: no real manager is reached.
const SYSTEMCTL: &str = r#"#!/bin/sh
if [ "$1" != --user ]; then echo '[]'; exit 0; fi
shift
case "$1" in
list-unit-files) echo '[{"unit_file":"fixture.service","state":"enabled","preset":null}]' ;;
list-units) echo '[]' ;;
show)
  shift
  for a; do
    case "$a" in
    -*) ;;
    fixture.service) printf 'Id=fixture.service\nDescription=Fixture service\nLoadState=loaded\nActiveState=active\nSubState=running\nResult=success\nMemoryCurrent=24000000\nFragmentPath=/etc/systemd/user/fixture.service\nUnitFileState=enabled\nTransient=no\n\n' ;;
    *) printf 'Id=%s\nLoadState=not-found\n\n' "$a" ;;
    esac
  done ;;
*) echo "refused" >&2; exit 1 ;;
esac
"#;

/// A journalctl whose user journal holds one failure of the fixture an
/// hour ago and one of a private workspace's desk two hours ago, and whose
/// system journal may not be read: no real journal is.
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
    printf '{"__CURSOR":"c2","__REALTIME_TIMESTAMP":"%s","MESSAGE_ID":"d9b373ed55a64feb8242e02dbe79a49c","USER_UNIT":"desk@hideaway.service","USER_INVOCATION_ID":"r2","UNIT_RESULT":"exit-code","MESSAGE":"desk@hideaway.service: Failed with result exit-code.","_SYSTEMD_USER_UNIT":"init.scope","_COMM":"systemd"}\n' "$(( at - 3600000000 ))"
    exit 0 ;;
  esac
done
"#;

fn start() -> Served<()> {
    let fakes = ahjo_testkit::fresh_dir("ahjo-host-page-fakes");
    write_script(&fakes.join("systemctl"), SYSTEMCTL);
    write_script(&fakes.join("journalctl"), JOURNALCTL);
    // A private workspace in the test's own folder, of which systemd says
    // nothing (so its desk is private), and no boot check: nothing of the
    // machine's own.
    let hideaway = fakes.join("hideaway");
    std::fs::create_dir_all(&hideaway).unwrap();
    std::fs::write(
        fakes.join("private.json"),
        format!(
            r#"{{"roots":[{{"path":{:?}}}]}}"#,
            hideaway.display().to_string()
        ),
    )
    .unwrap();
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
    let asked = Asked::default();
    cx.update(|cx| cx.set_global(asked.clone()));
    let (url, settings) = (running.url.clone(), dir.join("app.json"));
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_host_app::build_processes, ahjo_host_app::build, toy],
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
    // A click elsewhere puts the card away and leaves the keyboard where
    // the click put it: what is typed then does not search the events.
    click(cx, event);
    until(cx, "the event's card", |cx| {
        cx.debug_bounds("event-card-title").is_some()
    });
    click(cx, row);
    until(cx, "the card put away by a click", |cx| {
        cx.debug_bounds("event-card-title").is_none()
    });
    cx.simulate_input("zzz");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(event).is_some(),
        "the search was not typed in"
    );
    // Escape puts it away and gives the search the keyboard.
    click(cx, event);
    until(cx, "the event's card", |cx| {
        cx.debug_bounds("event-card-title").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "the card put away", |cx| {
        cx.debug_bounds("event-card-title").is_none()
    });
    cx.simulate_input("zzz");
    until(cx, "the search typed in", |cx| {
        cx.debug_bounds(event).is_none()
    });
    cx.simulate_keystrokes("backspace backspace backspace");
    until(cx, "the search emptied", |cx| {
        cx.debug_bounds(event).is_some()
    });

    // Send hands a session what the node said of the event, and nothing
    // else.
    let last = || asked.0.lock().unwrap().last().cloned();
    click(cx, event);
    until(cx, "the event's card again", |cx| {
        cx.debug_bounds("event-card-title").is_some()
    });
    cx.simulate_keystrokes("s");
    until(cx, "the event sent", |_| {
        matches!(last(), Some(Ask::Send { .. }))
    });
    let Some(Ask::Send { reference, target }) = last() else {
        unreachable!()
    };
    assert_eq!(target, None);
    let lines: Vec<&str> = reference.lines().collect();
    assert!(
        lines[0].starts_with("Event on ")
            && lines[0].ends_with("(failure, from the systemd journal): fixture failed"),
        "{reference}"
    );
    assert_eq!(
        lines[1..],
        [
            "fixture.service of the user's systemd failed. Exited with an error.",
            "Unit: fixture.service",
            "Event id: journal:c1",
        ],
        "{reference}"
    );

    // Report puts the card away first, so the report's picture is of the
    // page, then asks about the event on its node.
    cx.simulate_keystrokes("r");
    until(cx, "the event reported", |_| {
        matches!(last(), Some(Ask::Report { .. }))
    });
    assert!(cx.debug_bounds("event-card-title").is_none());
    let Some(Ask::Report {
        about,
        project,
        node,
    }) = last()
    else {
        unreachable!()
    };
    assert_eq!(about, reference);
    assert_eq!(project, None, "the fixture's owner is not known");
    assert_eq!(node.map(|n| n.to_string()), Some(running.id.clone()));

    // A private workspace's desk: its card tells its name and state and
    // asks for no log.
    let private = "event-row-journal:c2";
    until(cx, "the private desk's failure", |cx| {
        cx.debug_bounds(private).is_some()
    });
    click(cx, private);
    until(cx, "the private desk's card", |cx| {
        cx.debug_bounds("event-card-title").is_some()
    });
    assert!(cx.debug_bounds("event-card-reads-no-log").is_some());
    assert!(cx.debug_bounds("event-card-log").is_none());
    cx.simulate_keystrokes("escape");
    until(cx, "the private card put away", |cx| {
        cx.debug_bounds("event-card-title").is_none()
    });

    // Put away, a card leaves its row chosen and the search to type in:
    // Up and Down move along the rows, Enter opens the chosen one's card.
    assert!(cx.debug_bounds("event-chosen").is_some());
    cx.simulate_keystrokes("up enter");
    until(cx, "the fixture's card by the keys", |cx| {
        cx.debug_bounds("event-card-title").is_some()
    });
    assert!(cx.debug_bounds("event-card-reads-no-log").is_none());
    cx.simulate_keystrokes("escape");
    until(cx, "put away by the keys", |cx| {
        cx.debug_bounds("event-card-title").is_none()
    });
    cx.simulate_keystrokes("down enter");
    until(cx, "the desk's card by the keys", |cx| {
        cx.debug_bounds("event-card-reads-no-log").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "put away again", |cx| {
        cx.debug_bounds("event-card-title").is_none()
    });
    click(cx, "tab-host");
    until(cx, "a host reading", |cx| cx.debug_bounds("load").is_some());
    let _ = std::fs::remove_dir_all(dir);
}
