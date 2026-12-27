//! Swarm with two nodes in its settings: every page shows both, what is
//! done goes to the node it is on, one that goes leaves the other's work
//! standing, and the switch in Settings takes a node's things away and
//! brings them back. The app's real pages, against two nodes.
#![cfg(unix)]

use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::settings;
use ahjo_app_shell::Shell;
use ahjo_node_kit::{Built, Listing, Setup};
use ahjo_testkit::app::{bounds, click, until};
use ahjo_testkit::tmux::{Server, stubbed_path, write_script};
use ahjo_testkit::{fresh_dir, node::Node, sessions};
use gpui::{Entity, TestAppContext, VisualTestContext};
use serde_json::json;
use std::path::Path;
use std::sync::OnceLock;

const AREAS: &[Listing] = &[
    sessions::LISTING,
    ahjo_files::LISTING,
    ahjo_harness::LISTING,
    ahjo_issue::LISTING,
    ahjo_relays::LISTING,
];

fn show(shell: &Entity<Shell>, page: &str, cx: &mut VisualTestContext) {
    assert!(shell.update_in(cx, |s, window, cx| s.show_id(page, window, cx)));
}

/// Types into the field drawn with `selector`, over what it holds.
fn type_in(cx: &mut VisualTestContext, selector: &str, text: &str) {
    click(cx, selector);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(text);
}

#[gpui::test]
fn swarm_shows_every_node_that_is_on(cx: &mut TestAppContext) {
    let rt = tokio::runtime::Runtime::new().expect("a runtime");
    // The first node's own: its links end with it.
    let rt_one = tokio::runtime::Runtime::new().expect("a runtime");
    let home = fresh_dir("ahjo-swarm-nodes");
    let start = |rt: &tokio::runtime::Runtime| {
        rt.block_on(Node::start_at_home(home.clone(), AREAS, ""))
            .expect("the node starts")
    };
    let (one, two) = (start(&rt_one), start(&rt));
    for (node, title) in [(&one, "Alpha"), (&two, "Beta")] {
        rt.block_on(node.call(
            "relay_create",
            json!({ "slug": title.to_lowercase(), "title": title }),
        ))
        .expect("a relay");
    }
    let alpha = format!("relay-{}-alpha", one.id());
    let beta = format!("relay-{}-beta", two.id());

    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, settings) = (one.url(), home.join("app.json"));
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        let pages = ahjo_app_swarm::PAGES;
        ahjo_app_shell::start(pages, Some(url), Some(settings), window, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));
    let hub = shell.read_with(cx, |s, _| s.hub().clone());

    // With one node nothing asks which.
    show(&shell, "relays", cx);
    until(cx, "the first node's relay", |cx| {
        bounds(cx, &alpha).is_some()
    });
    click(cx, "new-relay");
    until(cx, "the form", |cx| bounds(cx, "relay-form").is_some());
    let on_one = format!("relay-form-node-{}", one.id());
    let on_two = format!("relay-form-node-{}", two.id());
    assert!(bounds(cx, &on_one).is_none(), "no choice of one node");
    click(cx, "relay-form-cancel");

    // The second is added in Settings, and named there.
    show(&shell, "settings", cx);
    until(cx, "the first node connected", |cx| {
        bounds(cx, "node-0-state:Connected").is_some()
    });
    type_in(cx, "node-new", "not an address");
    click(cx, "node-add");
    until(cx, "why it is not added", |cx| {
        bounds(cx, "node-refused").is_some()
    });
    type_in(cx, "node-new", &two.url());
    click(cx, "node-add");
    until(cx, "the second node connected", |cx| {
        bounds(cx, "node-1-state:Connected").is_some()
    });
    type_in(cx, "node-1-name", "Second");
    until(cx, "its name", |cx| {
        hub.read_with(cx, |hub, _| {
            (hub.settings.nodes.get(&two.id())).is_some_and(|known| known.name == "Second")
        })
    });

    // Named, it is called that at once wherever it shows, and stands after
    // the app's own.
    until(cx, "its name over its sessions", |cx| {
        bounds(cx, "rail-node:Second").is_some()
    });
    let [own, second] = [&one, &two]
        .map(|node| bounds(cx, &format!("node-{}", node.id())).expect("its sessions' head"));
    assert!(own.top() < second.top(), "the app's own node first");

    // Its things stand beside the first one's.
    show(&shell, "relays", cx);
    until(cx, "both nodes' relays", |cx| {
        bounds(cx, &alpha).is_some() && bounds(cx, &beta).is_some()
    });

    // A new relay is made on the node chosen for it, and only there.
    click(cx, "new-relay");
    until(cx, "a choice of node", |cx| bounds(cx, &on_one).is_some());
    click(cx, &on_two);
    type_in(cx, "relay-form-name", "Gamma");
    click(cx, "relay-form-submit");
    let gamma = format!("relay-{}-gamma", two.id());
    until(cx, "the new relay", |cx| bounds(cx, &gamma).is_some());
    let has = |node: &Node| {
        let shown = rt.block_on(node.call("relay_show", json!({ "relay": "gamma" })));
        shown.is_ok()
    };
    assert!(has(&two), "on the node chosen");
    assert!(!has(&one), "and not on the other");

    // Files shows one node's folders at a time, and asks which.
    show(&shell, "files", cx);
    let files_of = format!("files-node-{}", two.id());
    until(cx, "a choice of node in Files", |cx| {
        bounds(cx, &files_of).is_some()
    });

    // An agent on either node opens a page here.
    for (node, page) in [(&two, "relays"), (&one, "files")] {
        std::thread::scope(|scope| {
            let opened =
                scope.spawn(|| rt.block_on(node.call("view_open", json!({ "page": page }))));
            until(cx, "the app's answer", |_| opened.is_finished());
            let opened = opened.join().expect("the call");
            assert_eq!(opened.expect("the page opened")["page"], page);
        });
        assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some(page));
    }

    // Switched off, nothing of it is left, and nothing asks which node.
    show(&shell, "settings", cx);
    click(cx, "node-1-switch");
    until(cx, "it off", |cx| bounds(cx, "node-1-state:Off").is_some());
    show(&shell, "relays", cx);
    until(cx, "only the first one's relays", |cx| {
        bounds(cx, &alpha).is_some() && bounds(cx, &beta).is_none()
    });
    show(&shell, "files", cx);
    until(cx, "no choice in Files", |cx| {
        bounds(cx, &files_of).is_none()
    });
    // The one left cannot be switched off.
    show(&shell, "settings", cx);
    click(cx, "node-0-switch");
    assert_eq!(
        hub.read_with(cx, |hub, _| hub.fleet.clients().len()),
        1,
        "the app follows one node at least"
    );

    // On again, it is all back, under the name it was given.
    click(cx, "node-1-switch");
    show(&shell, "relays", cx);
    until(cx, "the second one's relays again", |cx| {
        bounds(cx, &beta).is_some() && bounds(cx, &gamma).is_some()
    });

    // The first, the app's own, goes: the second works on.
    rt_one.block_on(one.stop());
    rt_one.shutdown_background();
    until(cx, "the first one gone", |cx| {
        hub.read_with(cx, |hub, _| hub.fleet.here().state != LinkState::Open)
    });
    click(cx, "new-relay");
    until(cx, "the form", |cx| bounds(cx, "relay-form").is_some());
    if bounds(cx, &on_two).is_some() {
        click(cx, &on_two);
    }
    type_in(cx, "relay-form-name", "Delta");
    click(cx, "relay-form-submit");
    let delta = format!("relay-{}-delta", two.id());
    until(cx, "a relay on the node that is left", |cx| {
        bounds(cx, &delta).is_some()
    });
    rt.block_on(two.stop());
}

static BD: OnceLock<String> = OnceLock::new();
fn build_issue(setup: &Setup) -> anyhow::Result<Built> {
    let (bd, gh) = (
        ahjo_issue::Bd::new(BD.get().unwrap()),
        ahjo_issue::Gh::new("false"),
    );
    ahjo_issue::build_with(setup, bd, gh)
}
/// Every area with a page here, over what the test puts on each node.
const EVERY: &[Listing] = &[
    ahjo_terminals::LISTING,
    ahjo_scheduled::LISTING,
    ahjo_harness::LISTING,
    ahjo_host::LISTING,
    Listing {
        build: &build_issue,
        ..ahjo_issue::LISTING
    },
];

/// Puts now at 12:xx in this process's zone, so the day shown has most of a
/// prompt's sends still to come whenever the test runs.
fn midday() {
    let utc = jiff::Timestamp::now().to_zoned(jiff::tz::TimeZone::UTC);
    // An `Etc/GMT` name's sign is the reverse of its offset.
    let zone = format!("Etc/GMT{:+}", utc.hour() - 12);
    // SAFETY: called before the test starts a thread or reads the zone; each
    // test is a process of its own.
    unsafe { std::env::set_var("TZ", zone.replace("+0", "")) };
}

/// A `bd` that answers with the store's own file, and a `systemctl` that
/// knows one service: no real one is reached.
fn stand_ins(dir: &Path) {
    let bd = dir.join("bd");
    write_script(
        &bd,
        r#"#!/bin/sh
if [ "$2" = config ]; then echo '{"value":"fixture"}'; exit 0; fi
if [ "$2" = comments ]; then echo '[]'; exit 0; fi
cat fixture.json
"#,
    );
    BD.set(bd.to_string_lossy().into_owned()).unwrap();
    write_script(
        &dir.join("systemctl"),
        r#"#!/bin/sh
if [ "$1" != --user ]; then echo '[]'; exit 0; fi
case "$2" in
list-unit-files) echo '[{"unit_file":"fixture.service","state":"enabled","preset":null}]' ;;
list-units) echo '[]' ;;
show) printf 'Id=fixture.service\nDescription=Fixture\nLoadState=loaded\nActiveState=active\nSubState=running\nResult=success\nFragmentPath=/etc/systemd/user/fixture.service\nUnitFileState=enabled\nTransient=no\n\n' ;;
*) echo refused >&2; exit 1 ;;
esac
"#,
    );
    write_script(&dir.join("journalctl"), "#!/bin/sh\necho '[]'\n");
    // SAFETY: before any thread starts, as in `midday`.
    unsafe { std::env::set_var("PATH", stubbed_path(dir)) };
}

#[gpui::test]
fn every_page_shows_both_nodes_and_acts_on_the_right_one(cx: &mut TestAppContext) {
    midday();
    let (Some(tmux_one), Some(tmux_two)) = (
        Server::start_in("swarm-nodes-one"),
        Server::start_in("swarm-nodes-two"),
    ) else {
        return;
    };
    let home = fresh_dir("ahjo-swarm-every-page");
    stand_ins(&home);
    let rt = tokio::runtime::Runtime::new().expect("a runtime");
    // Each node has a session, a prompt, a saved agent and a project of its
    // own, named for it.
    let start = |tmux: &Server, name: &str| {
        tmux.new_session(name, 100, 30);
        let store = home.join(format!("{name}-work"));
        std::fs::create_dir_all(store.join(".beads")).unwrap();
        let bead = json!([{ "id": format!("{name}-1"), "title": "Its work", "status": "open",
            "created_at": "2026-11-01T00:00:00Z", "updated_at": "2026-11-01T00:00:00Z" }]);
        std::fs::write(store.join("fixture.json"), bead.to_string()).unwrap();
        let config = format!(
            "[terminals]\nsocket = {:?}\n[scheduled]\ndir = {:?}\n[issue]\nprojects = [{:?}]\n\
             [host]\nsetup = \"\"\nboot_check = {:?}\n",
            tmux.socket_path(),
            home.join(format!("{name}-prompts")),
            format!("beads {}", store.display()),
            home.join("no-boot-check").display().to_string(),
        );
        rt.block_on(async {
            let node = Node::start_at_home(home.clone(), EVERY, &config)
                .await
                .expect("a node");
            let prompt =
                json!({ "name": name, "prompt": "echo hi", "sessions": [name], "every": 30 });
            node.call("scheduled_create", prompt)
                .await
                .expect("a prompt");
            let agent = json!({ "id": name, "name": name, "instructions": "Be brief.",
                "harness": "openai-codex", "model": "default", "effort": "high" });
            node.call("agent_create", agent)
                .await
                .expect("a saved agent");
            node
        })
    };
    let one = start(&tmux_one, "reader");
    let two = start(&tmux_two, "writer");

    // Both are in the settings already, as after a restart.
    let settings = home.join("app.json");
    let kept = json!({ "node": one.url(), "others": [two.url()] });
    std::fs::write(&settings, kept.to_string()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(ahjo_app_swarm::PAGES, None, Some(settings), window, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(900.)));

    // Sessions: both listed, and what is typed reaches the one opened.
    let row = |node: &Node, name: &str| format!("row-{}::{name}", node.id());
    until(cx, "both nodes' sessions", |cx| {
        bounds(cx, &row(&one, "reader")).is_some() && bounds(cx, &row(&two, "writer")).is_some()
    });
    click(cx, &row(&two, "writer"));
    let said = |tmux: &Server, name: &str| tmux.run(&["capture-pane", "-p", "-t", name]);
    until(cx, "what was typed, on its own node", |cx| {
        if !said(&tmux_two, "writer").contains("typed-42") {
            cx.simulate_input("echo typed-$((6*7))");
            cx.simulate_keystrokes("enter");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        said(&tmux_two, "writer").contains("typed-42")
    });
    assert!(!said(&tmux_one, "reader").contains("typed"));

    // Scheduled: both prompts in the agenda.
    show(&shell, "scheduled", cx);
    click(cx, "operations-agenda");
    let prompt =
        |name: &str, cx: &mut VisualTestContext| bounds(cx, &format!("agenda-{name}")).is_some();
    until(cx, "both nodes' prompts", |cx| {
        prompt("reader", cx) && prompt("writer", cx)
    });

    // Processes: each node's services, one node at a time or both.
    show(&shell, "processes", cx);
    for node in [&two, &one] {
        let service = format!("process-row-{}-user/fixture.service", node.id());
        until(cx, "the node's service", |cx| {
            let named = shell.read_with(cx, |s, cx| {
                settings::label(&s.hub().read(cx).settings.nodes, &node.id())
            });
            let pick = format!("host-node-{named}");
            if bounds(cx, &service).is_none() && bounds(cx, &pick).is_some() {
                click(cx, &pick);
            }
            bounds(cx, &service).is_some()
        });
    }

    // Renamed, both are told apart by their names here.
    show(&shell, "settings", cx);
    for (i, name) in ["Reading", "Writing"].into_iter().enumerate() {
        type_in(cx, &format!("node-{i}-name"), name);
        cx.simulate_keystrokes("enter");
    }
    show(&shell, "processes", cx);
    until(cx, "each node by its name", |cx| {
        ["Reading", "Writing"]
            .iter()
            .all(|name| bounds(cx, &format!("processes-node:{name}")).is_some())
    });

    // Issues: a project of each.
    show(&shell, "issue", cx);
    click(cx, "issue-layout-tree");
    for name in ["writer", "reader"] {
        let pick = format!("issue-pick-{name}");
        until(cx, "the projects to choose from", |cx| {
            // The page asks by itself while none is chosen.
            if bounds(cx, &pick).is_none() && bounds(cx, "issue-project").is_some() {
                click(cx, "issue-project");
            }
            bounds(cx, &pick).is_some()
        });
        click(cx, &pick);
        let item = format!("issue-row-{name}-1");
        until(cx, "its work", |cx| bounds(cx, &item).is_some());
    }

    // Saved agents: both nodes' in one list.
    show(&shell, "agents", cx);
    until(cx, "both nodes' saved agents", |cx| {
        bounds(cx, "agents-agent-reader").is_some() && bounds(cx, "agents-agent-writer").is_some()
    });

    // Its session put in a window.
    show(&shell, "sessions", cx);
    cx.simulate_keystrokes("escape");
    let from = bounds(cx, &row(&two, "writer")).expect("its row").center();
    let to = bounds(cx, "window-0").expect("the window").center();
    let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::none());
    cx.simulate_mouse_down(from, left, none);
    cx.simulate_mouse_move(from + gpui::point(gpui::px(12.), gpui::px(0.)), left, none);
    cx.simulate_mouse_move(to, left, none);
    cx.simulate_mouse_up(to, left, none);
    until(cx, "it in the window", |cx| {
        bounds(cx, "window-send-0").is_some()
    });

    // Off, it leaves every page that listed it.
    show(&shell, "settings", cx);
    click(cx, "node-1-switch");
    show(&shell, "agents", cx);
    until(cx, "its saved agents gone", |cx| {
        bounds(cx, "agents-agent-reader").is_some() && bounds(cx, "agents-agent-writer").is_none()
    });
    show(&shell, "sessions", cx);
    until(cx, "its sessions gone", |cx| {
        bounds(cx, &row(&one, "reader")).is_some() && bounds(cx, &row(&two, "writer")).is_none()
    });
    assert!(bounds(cx, "node-off").is_some(), "its window says why");
    show(&shell, "scheduled", cx);
    until(cx, "its prompts gone", |cx| {
        prompt("reader", cx) && !prompt("writer", cx)
    });
    show(&shell, "issue", cx);
    until(cx, "its project gone", |cx| {
        if bounds(cx, "issue-pick-reader").is_none() && bounds(cx, "issue-project").is_some() {
            click(cx, "issue-project");
        }
        bounds(cx, "issue-pick-reader").is_some()
    });
    assert!(bounds(cx, "issue-pick-writer").is_none());
    // Its session runs on.
    assert!(said(&tmux_two, "writer").contains("typed-42"));
    rt.block_on(async {
        one.stop().await;
        two.stop().await;
    });
}
