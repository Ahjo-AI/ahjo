//! The Sessions page in the app against a real node (terminals over a
//! scratch tmux, started through the testkit): a session attached to a
//! window takes what is typed and shows its output, and a toy page hands a
//! reference into that session through the Send ask and starts sessions
//! through the Launch ask; other pages read the sessions the page publishes
//! and open views beside it. Linux and macOS only;
//! skips without tmux unless `AHJO_REQUIRE_TMUX=1`.
#![cfg(unix)]

use std::cell::RefCell;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use ahjo_app_kit::ask::SessionTarget;
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::panel::{Panel, PanelView};
use ahjo_app_kit::{Answers, Ask, Host, Mounted, Page, mount};
use ahjo_app_shell::Shell;
use ahjo_core::NodeId;
use ahjo_node_kit::Listing;
use ahjo_terminals_app::Terminals;
use ahjo_terminals_app::store::sessions::Key;
use ahjo_terminals_app::store::workspace::MAX_WINDOWS;
use ahjo_terminals_contract::SessionList;
use ahjo_terminals_contract::drawn::DrawnAt;
use ahjo_testkit::node::Node;
use ahjo_testkit::tmux::Server;
use gpui::{
    Entity, Focusable, Modifiers, TestAppContext, VisualTestContext, Window, div, point,
    prelude::*, px,
};
use serde_json::{Value, json};

const AREAS: &[Listing] = &[ahjo_terminals::LISTING];
const AREAS_WITH_FILES: &[Listing] = &[ahjo_terminals::LISTING, ahjo_files::LISTING];
/// With no scheduled prompts, and relays with one run that is not read.
const AREAS_WITH_A_TORN_RUN: &[Listing] = &[
    ahjo_terminals::LISTING,
    Listing {
        name: "relays",
        kinds: &[],
        commands: &["run_list", "scheduled_list"],
        build: &|setup| ahjo_node_kit::Built::now(TornRun(setup.node.id.to_string())),
    },
];
const AREAS_WITH_HARNESS: &[Listing] = &[ahjo_terminals::LISTING, ahjo_harness::LISTING];

struct TornRun(String);

impl ahjo_node_kit::Area for TornRun {
    fn commands(&self) -> Vec<ahjo_node_kit::Command> {
        use ahjo_node_kit::{Command, Effect::Reads};
        use ahjo_relays_contract::run_commands::{RunList, RunsListed};
        use ahjo_scheduled_contract::commands::{ScheduledList, ScheduledListed};
        let runs = serde_json::json!({ "node": self.0, "runs": [], "unread": [
            { "run_id": "run_torn", "why": "its last line is cut off" },
        ] });
        let prompts = serde_json::json!({ "node": self.0, "scheduled_prompts": [] });
        vec![
            Command::for_request(Reads, move |_: RunList| {
                let runs = runs.clone();
                async move { Ok(serde_json::from_value::<RunsListed>(runs).unwrap()) }
            }),
            Command::for_request(Reads, move |_: ScheduledList| {
                let prompts = prompts.clone();
                async move { Ok(serde_json::from_value::<ScheduledListed>(prompts).unwrap()) }
            }),
        ]
    }
}

thread_local! {
    static PAGE: RefCell<Option<Entity<Terminals>>> = const { RefCell::new(None) };
    static ITEM_ASK: RefCell<Option<Ask>> = const { RefCell::new(None) };
}

/// The Sessions page, kept where the test can read what it shows.
fn terminals(host: Host, window: &mut Window, cx: &mut gpui::App) -> Mounted {
    mount(host, window, cx, |host, window, cx| {
        PAGE.with(|p| *p.borrow_mut() = Some(cx.entity()));
        Terminals::new(host, window, cx)
    })
}

/// A page that hands a reference to a session, as any page may.
struct Toy {
    host: Host,
}

/// What the toy hands over: a command, so the session's output shows it
/// arrived and ran.
const REFERENCE: &str = "echo sent-$((40+2))";

impl Page for Toy {
    const ID: &'static str = "toy";
    const TITLE: &'static str = "Toy";
    const ANSWERS: &'static [Answers] = &[
        Answers::Reveal("item"),
        Answers::Reveal("agent"),
        Answers::Reveal("new-prompt"),
        Answers::OpenPath,
    ];

    fn answer(&mut self, ask: Ask, _: &'static str, _: &mut Window, cx: &mut Context<Self>) {
        if ask.beside() {
            let note = cx.new(|cx| Note(cx.focus_handle()));
            self.host.show_panel(Panel::new("note", note), cx);
        }
        ITEM_ASK.with(|slot| *slot.borrow_mut() = Some(ask));
    }
}

impl Render for Toy {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let host = self.host.clone();
        div()
            .size_full()
            .child(
                div()
                    .id("toy-send")
                    .debug_selector(|| "toy-send".into())
                    .w(px(80.))
                    .h(px(30.))
                    .child("Send")
                    .on_click({
                        let host = host.clone();
                        move |_, _, cx| {
                            let ask = Ask::Send {
                                reference: REFERENCE.into(),
                                target: None,
                            };
                            host.ask(ask, cx).expect("the Sessions page answers it");
                        }
                    }),
            )
            .child(
                div()
                    .id("toy-send-beta")
                    .debug_selector(|| "toy-send-beta".into())
                    .w(px(80.))
                    .h(px(30.))
                    .child("Send to beta")
                    .on_click(move |_, _, cx| {
                        let node = host.nodes(cx).remove(0).id;
                        let target = SessionTarget {
                            node,
                            user: String::new(),
                            name: "beta".into(),
                        };
                        let ask = Ask::Send {
                            reference: REFERENCE.into(),
                            target: Some(target),
                        };
                        host.ask(ask, cx).expect("the Sessions page answers it");
                    }),
            )
    }
}

fn toy(host: Host, window: &mut Window, cx: &mut gpui::App) -> Mounted {
    mount(host, window, cx, |host, _, _| Toy { host })
}

/// A running node, on its own thread and runtime.
struct Running {
    url: String,
    node: String,
    socket: std::path::PathBuf,
    fixture: std::path::PathBuf,
    stop: mpsc::Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            let _waiting = waiting("the node and its tmux to stop");
            let _ = thread.join();
        }
        SERVERS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|s| *s != self.socket);
    }
}

/// The sockets of the tmux servers the running tests started, which the
/// watchdog stops before it ends a stuck run: nothing would stop them then.
static SERVERS: std::sync::Mutex<Vec<std::path::PathBuf>> = std::sync::Mutex::new(Vec::new());

/// A node following a scratch tmux server with one session, `alpha`.
fn start(label: &str) -> Option<Running> {
    start_with_harness(label, false)
}

fn start_with_harness(label: &str, harness: bool) -> Option<Running> {
    start_with_restart_harness(label, harness, false)
}

fn start_with_restart_harness(label: &str, harness: bool, restart: bool) -> Option<Running> {
    start_config(label, harness, restart, false, false)
}

fn start_config(
    label: &str,
    harness: bool,
    restart: bool,
    files: bool,
    bash: bool,
) -> Option<Running> {
    let areas = if files { AREAS_WITH_FILES } else { AREAS };
    start_areas(label, harness, restart, areas, bash, None)
}

/// [`start_config`] on a node with `areas`, which reads the quota of Claude
/// and agy with the programs in `quota`, a home of its own, when it has one.
fn start_areas(
    label: &str,
    harness: bool,
    restart: bool,
    areas: &'static [Listing],
    bash: bool,
    quota: Option<std::path::PathBuf>,
) -> Option<Running> {
    let label = label.to_string();
    let (ready, wait) = mpsc::channel();
    let (stop, stopped) = mpsc::channel();
    let thread = std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().expect("a runtime");
        rt.block_on(async move {
            let Some(tmux) = Server::start_in(&label) else {
                let _ = ready.send(None);
                return;
            };
            tmux.new_session("alpha", 100, 30);
            tmux.new_session("beta", 100, 30);
            if bash {
                for session in ["alpha", "beta"] {
                    tmux.run(&["respawn-pane", "-k", "-t", session, "env PS1='ready> ' /bin/bash --noprofile --norc -i"]);
                    // Readline enables bracketed paste before drawing this
                    // prompt. Only tmux sees that happen, before node start.
                    ahjo_testkit::tmux::eventually("bash prompt", || {
                        tmux.run(&["capture-pane", "-p", "-t", session]).contains("ready>").then_some(())
                    }).await;
                }
            }
            let dir = ahjo_testkit::fresh_dir("flags-ui");
            let binary = dir.join("fake");
            let launch = dir.join("launch.conf");
            if harness {
                ahjo_testkit::tmux::write_script(
                    &binary,
                    format!("#!/bin/sh\nif [ \"$1\" = --help ]; then printf 'Options:\\n  -v, --verbose  Verbose output\\n'; exit; fi\nprintf '%s|%s\\n' \"$PWD\" \"$*\" >> '{}'\nprintf '\\033[?2004h'\nwhile :; do sleep 1; done\n", dir.join("runs").display()),
                );
                let config = if restart {
                    format!("harness fake {} --marker\nfolder {}\n", binary.display(), dir.display())
                } else {
                    format!("harness fake {}\n", binary.display())
                };
                std::fs::write(&launch, config).unwrap();
            }
            let config = format!(
                "[terminals]\nsocket = {:?}\nlaunch = {:?}\n",
                tmux.socket_path(),
                launch
            );
            let config = if areas.iter().any(|area| area.name == ahjo_files::LISTING.name) {
                format!("{config}\n[files]\nroots = [{:?}]\n", dir.display().to_string())
            } else {
                config
            };
            let (areas, config) = match &quota {
                Some(home) => (
                    AREAS_WITH_HARNESS,
                    format!(
                        "{config}\n[harness]\nhome = {home:?}\npath = [{home:?}]\nquota = [\"claude\", \"agy\"]\n"
                    ),
                ),
                None => (areas, config),
            };
            let node = Node::start(areas, &config).await.expect("a node");
            let _ = ready.send(Some((node.url(), node.id(), tmux.socket_path(), dir.clone())));
            while stopped.try_recv().is_err() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            node.stop().await;
            let _ = std::fs::remove_dir_all(dir);
        });
    });
    let started = {
        let _waiting = waiting("the node to start");
        wait.recv().expect("the node thread")
    };
    match started {
        Some((url, node, socket, fixture)) => Some(Running {
            socket: {
                SERVERS
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push(socket.clone());
                socket
            },
            url,
            node,
            fixture,
            stop,
            thread: Some(thread),
        }),
        None => {
            let _ = thread.join();
            assert!(
                std::env::var_os("AHJO_REQUIRE_TMUX").is_none(),
                "AHJO_REQUIRE_TMUX is set but tmux did not start"
            );
            None
        }
    }
}

/// A test still in one wait this long is stuck where its own deadline cannot
/// fire: in a call that blocks, a scheduler that never parks, a node that
/// never stops.
const STUCK: Duration = Duration::from_secs(60);

/// What each test is waiting for, and since when, by test name.
static WAITS: std::sync::Mutex<std::collections::BTreeMap<String, (String, Instant)>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// The calling test waits for `what` until this is dropped. A watchdog ends
/// the whole run, naming the test and the wait, once any wait is [`STUCK`]:
/// a hang becomes a failure that says where it was.
struct Waiting(String);

fn waiting(what: &str) -> Waiting {
    static WATCHDOG: std::sync::Once = std::sync::Once::new();
    WATCHDOG.call_once(|| {
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(1));
                let waits = WAITS.lock().unwrap_or_else(|e| e.into_inner());
                if let Some((test, (what, since))) =
                    waits.iter().find(|(_, (_, since))| since.elapsed() > STUCK)
                {
                    // Past the test harness's capture, which shows output
                    // only once a test ends.
                    use std::io::Write;
                    let _ = writeln!(
                        std::io::stderr(),
                        "{test} is stuck: waiting for {what} for {:?}; ending the run",
                        since.elapsed()
                    );
                    let servers = SERVERS.lock().unwrap_or_else(|e| e.into_inner());
                    for socket in servers.iter() {
                        let _ = std::process::Command::new(
                            std::env::var_os("AHJO_TMUX").unwrap_or_else(|| "tmux".into()),
                        )
                        .arg("-S")
                        .arg(socket)
                        .arg("kill-server")
                        .output();
                    }
                    std::process::abort();
                }
            }
        });
    });
    let test = std::thread::current()
        .name()
        .unwrap_or("a test")
        .to_string();
    WAITS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(test.clone(), (what.to_string(), Instant::now()));
    Waiting(test)
}

impl Drop for Waiting {
    fn drop(&mut self) {
        WAITS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}

fn until(
    cx: &mut VisualTestContext,
    what: &str,
    mut ok: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let _waiting = waiting(what);
    let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(15));
    loop {
        // A frame, as a platform delivers one: what slides moves on.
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

fn click(cx: &mut VisualTestContext, selector: String) {
    ahjo_testkit::app::click(cx, &selector);
}

/// What the page's first window shows.
fn shown(cx: &mut VisualTestContext) -> String {
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    page.read_with(cx, |p, _| p.window_text(0))
        .unwrap_or_default()
}

/// The app with the Sessions page and the toy against `running`, the
/// page shown and `alpha` attached to its first window.
fn open_with_alpha<'a>(
    running: &Running,
    name: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Shell>, &'a mut VisualTestContext, std::path::PathBuf) {
    open_pages_with_alpha(running, name, &[terminals, toy], cx)
}

/// [`open_with_alpha`] with `pages` mounted instead of the page and the toy.
fn open_pages_with_alpha<'a>(
    running: &Running,
    name: &str,
    pages: &'static [ahjo_app_kit::Build],
    cx: &'a mut TestAppContext,
) -> (Entity<Shell>, &'a mut VisualTestContext, std::path::PathBuf) {
    let settings = std::env::temp_dir()
        .join(format!("ahjo-terminals-{name}-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().expect("its folder")).expect("a folder");
    // The node and the link run on their own threads.
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, path) = (running.url.clone(), settings.clone());
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(pages, Some(url), Some(path), window, cx)
    });
    until(cx, "the link to open", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    until(cx, "the Sessions page to show", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("sessions")
    });
    // The rail lists alpha; its menu's Attach to window puts it in one.
    let row = format!("row-{}::alpha", running.node);
    let leaked: &'static str = Box::leak(row.clone().into_boxed_str());
    until(cx, "alpha in the rail", |cx| {
        cx.debug_bounds(leaked).is_some()
    });
    ahjo_testkit::app::right_click(cx, leaked);
    ahjo_testkit::app::until(cx, "the session's menu", |cx| {
        cx.debug_bounds("menu-label-Attach to window").is_some()
    });
    ahjo_testkit::app::click(cx, "menu-label-Attach to window");
    until(cx, "alpha's screen in the window", |cx| {
        !shown(cx).trim().is_empty()
    });
    // The window then sizes alpha to its grid, and the screen tmux sends
    // for the new size starts the window's terminal over: a selection made
    // before it arrives is gone, and rows can move.
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    until(cx, "alpha's screen at the grid its window claimed", |cx| {
        page.read_with(cx, |p, _| {
            let Some(at) = p.slot_pane(0) else {
                return false;
            };
            let (Some(claimed), Some(screen)) = (
                p.fleet.claimed(&at.node, at.pane),
                p.fleet.screen(&at.node, at.pane),
            ) else {
                return false;
            };
            let s = screen.lock();
            (s.cols, s.rows) == (claimed.cols as usize, claimed.rows as usize)
        })
    });
    (shell, cx, settings)
}

/// Waits for the page to say it draws the words of exactly `names` at `at`,
/// as a report reads it.
fn until_drawn(
    cx: &mut VisualTestContext,
    shell: &Entity<Shell>,
    at: ahjo_terminals_contract::drawn::DrawnAt,
    names: &[&str],
) {
    use ahjo_terminals_contract::drawn::SessionsDrawn;
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()));
    let drawn = cx.update(|_, cx| host.model::<SessionsDrawn>(cx)).unwrap();
    until(cx, &format!("{names:?} drawn at {at:?}"), |cx| {
        drawn.read_with(cx, |d, _| {
            let there = d.drawn.iter().filter(|d| d.at == at);
            there.map(|d| d.name.as_str()).collect::<Vec<_>>() == names
        })
    });
}

/// A new folder `name` beside the test's settings, which a session started
/// there is named after.
fn folder_named(settings: &std::path::Path, name: &str) -> String {
    let folder = settings.parent().expect("its folder").join(name);
    std::fs::create_dir_all(&folder).unwrap();
    folder.to_string_lossy().into_owned()
}

#[gpui::test]
fn a_session_in_a_window_takes_typing_and_shows_its_output(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-page-typing") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "typing", cx);
    cx.simulate_input("echo typed-$((6*7))");
    cx.simulate_keystrokes("enter");
    until(cx, "the output in the window", |cx| {
        shown(cx).contains("typed-42")
    });
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// ahjo-c8mk: while its tmux server does not answer, a session's last screen
/// stays under words that say so, the rail names the server, and nothing is
/// typed to it; once it answers, the window goes on by itself.
#[gpui::test]
fn a_window_says_that_its_tmux_server_does_not_answer(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-page-silent") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "silent", cx);
    cx.simulate_input("echo before-$((6*7))");
    cx.simulate_keystrokes("enter");
    until(cx, "the output in the window", |cx| {
        shown(cx).contains("before-42")
    });
    assert!(cx.debug_bounds("rail-no-answer").is_none());

    let hangs = hang(&running);
    until(cx, "the window and the rail to say so", |cx| {
        cx.debug_bounds("waiting-for").is_some() && cx.debug_bounds("rail-no-answer").is_some()
    });
    cx.simulate_input("lost");

    drop(hangs);
    until(cx, "the words to go", |cx| {
        cx.debug_bounds("waiting-for").is_none() && cx.debug_bounds("rail-no-answer").is_none()
    });
    cx.simulate_input("echo after-$((6*7))");
    cx.simulate_keystrokes("enter");
    until(cx, "typing to go on", |cx| shown(cx).contains("after-42"));
    assert!(!shown(cx).contains("lost"), "{}", shown(cx));
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

#[gpui::test]
fn a_page_hands_a_reference_into_a_session_through_send(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-page-send") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "send", cx);
    click(cx, "tab-toy".into());
    until(cx, "the toy page to show", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("toy")
    });
    click(cx, "toy-send".into());
    // Send opens in the panel beside the page that asked, which stays
    // shown (sending an item keeps the user on Work), aimed at the
    // session of the window that last had focus, named at its top.
    until(cx, "Send in the panel", |cx| {
        cx.debug_bounds("send-go").is_some() && cx.debug_bounds("panel-right").is_some()
    });
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy"));
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let aimed = page.read_with(cx, |p, _| p.send.targets.first().cloned());
    assert_eq!(aimed.map(|k| k.name), Some("alpha".to_string()));
    assert!(
        cx.debug_bounds("send-aimed-alpha").is_some(),
        "named at the top"
    );
    click(cx, "send-go".into());
    until(cx, "the panel closed once sent", |cx| {
        cx.debug_bounds("send-go").is_none() && cx.debug_bounds("panel-right").is_none()
    });
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy"));
    click(cx, "tab-sessions-0".into());
    until(cx, "the reference's output in the session", |cx| {
        shown(cx).contains("sent-42")
    });
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// From another page, a session opens and starts where the user is
/// (desk AH138): a click in the Sessions list, New's start form and the
/// quick shell each open the session in Peek over that page, which stays
/// shown, and the windows stay as they were.
#[gpui::test]
fn sessions_open_and_start_in_peek_over_another_page(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-peek-here") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "peek-here", cx);
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    click(cx, "tab-toy".into());
    until(cx, "the toy page to show", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("toy")
    });
    let windows = page.read_with(cx, |p, _| p.settings.workspace.clone());
    let on_toy = |cx: &mut VisualTestContext, what: &str| {
        assert_eq!(
            shell.read_with(cx, |s, _| s.shown_page()),
            Some("toy"),
            "{what} left the page"
        );
        assert_eq!(
            page.read_with(cx, |p, _| p.settings.workspace.clone()),
            windows,
            "{what} changed the windows"
        );
    };
    let peeked = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| p.peek.as_ref().map(|k| k.key.name.clone()))
    };

    // A click in the Sessions list peeks; what is typed reaches the session.
    click(cx, format!("row-{}::beta", running.node));
    until(cx, "beta in Peek", |cx| {
        peeked(cx).as_deref() == Some("beta") && cx.debug_bounds("peek-body").is_some()
    });
    on_toy(cx, "a click in the list");
    cx.simulate_input("echo peeked-$((40+2))");
    cx.simulate_keystrokes("enter");
    until(cx, "beta to take what was typed", |_| {
        tmux(&running, &["capture-pane", "-p", "-t", "beta"]).contains("peeked-42")
    });
    cx.simulate_keystrokes("shift-escape");
    until(cx, "Peek closed", |cx| cx.debug_bounds("peek").is_none());

    // New opens the start form over the page; the session it starts opens
    // in Peek there.
    click(cx, "rail-new".into());
    let launch: &'static str = Box::leak(format!("launch-{}", MAX_WINDOWS + 1).into_boxed_str());
    until(cx, "the start form", |cx| {
        cx.debug_bounds("start-form").is_some() && cx.debug_bounds(launch).is_some()
    });
    on_toy(cx, "New");
    // The keyboard is in the form: Enter starts the session.
    let form = page.read_with(cx, |p, _| p.launchers[MAX_WINDOWS + 1].clone());
    assert!(
        cx.update(|window, cx| form.read(cx).holds_keyboard(window, cx)),
        "the start form has the keyboard"
    );
    cx.simulate_keystrokes("enter");
    until(cx, "the started session in Peek", |cx| {
        cx.debug_bounds("start-form").is_none()
            && peeked(cx).is_some_and(|n| n != "beta")
            && cx.debug_bounds("peek-body").is_some()
    });
    on_toy(cx, "starting from the form");
    cx.simulate_keystrokes("shift-escape");
    until(cx, "Peek closed", |cx| cx.debug_bounds("peek").is_none());

    // The quick shell starts in Peek too.
    cx.simulate_keystrokes("ctrl-shift-t");
    until(cx, "the shell in Peek", |cx| {
        peeked(cx).is_some_and(|n| n.starts_with("shell"))
    });
    on_toy(cx, "the quick shell");
    cx.simulate_keystrokes("shift-escape");
    until(cx, "Peek closed", |cx| cx.debug_bounds("peek").is_none());

    // A session the page asks to start opens in Peek over it.
    let toy = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    let folder = folder_named(&settings, "asked");
    let ask = Ask::Launch {
        node: NodeId(running.node.clone()),
        folder: folder.to_string(),
        issue: None,
    };
    cx.update(|_, cx| toy.ask(ask, cx)).expect("answered");
    until(cx, "the asked session in Peek", |cx| {
        peeked(cx).as_deref() == Some("asked")
    });
    on_toy(cx, "a page's Launch");
    cx.simulate_keystrokes("shift-escape");
    until(cx, "Peek closed", |cx| cx.debug_bounds("peek").is_none());

    // The user went to another page before the node answered: the session
    // starts, and Peek does not open over what they do now.
    let ask = Ask::Launch {
        node: NodeId(running.node.clone()),
        folder: folder_named(&settings, "late").to_string(),
        issue: None,
    };
    let waits = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| !p.launches.is_empty());
    ahjo_testkit::app::held_still(cx, "tab-sessions-0");
    cx.update(|_, cx| toy.ask(ask, cx)).expect("answered");
    // Before the node's answer is taken.
    ahjo_testkit::app::in_one_turn(cx, &[ahjo_testkit::app::Gesture::Click("tab-sessions-0")]);
    until(cx, "the late session to start", |cx| {
        !waits(cx) && page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "late"))
    });
    assert_eq!(peeked(cx), None, "Peek opened over another page");
    click(cx, "tab-toy".into());
    click(cx, format!("row-{}::asked", running.node));
    until(cx, "asked in Peek again", |cx| {
        peeked(cx).as_deref() == Some("asked")
    });

    // Scheduling a prompt from Peek hands the session to the page that
    // schedules, and Peek does not stay over it.
    ITEM_ASK.with(|slot| *slot.borrow_mut() = None);
    let schedule = page.read_with(cx, |p, _| {
        let key = p.peek.as_ref().expect("peeked").key.clone();
        let rows = p.row_menu(&key).into_iter();
        let mut row = rows.filter(|r| r.label == "Schedule a prompt…");
        row.next().expect("the menu offers it").run.unwrap()
    });
    cx.update(|window, cx| schedule(window, cx));
    until(cx, "Peek gone from over the page asked", |cx| {
        cx.debug_bounds("peek").is_none()
    });
    let asked = ITEM_ASK.with(|slot| slot.borrow().clone());
    assert!(
        matches!(&asked, Some(Ask::Reveal { what, id, .. }) if what == "new-prompt" && id == "asked"),
        "{asked:?}"
    );
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// Send left open in the panel stays there as the pages change: it is the
/// window's, not the page's that asked.
#[gpui::test]
fn send_left_open_stays_beside_every_page(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-page-send-stays") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "stays", cx);
    click(cx, "tab-toy".into());
    until(cx, "the toy page to show", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("toy")
    });
    click(cx, "toy-send".into());
    until(cx, "Send in the panel", |cx| {
        cx.debug_bounds("send-go").is_some()
    });
    click(cx, "tab-sessions-0".into());
    until(cx, "the Sessions page", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("sessions")
    });
    assert!(cx.debug_bounds("send-go").is_some());
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

#[gpui::test]
fn an_ask_that_names_a_session_aims_send_at_it_not_at_the_focused_one(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-page-target") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "target", cx);
    click(cx, "tab-toy".into());
    until(cx, "the toy page to show", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("toy")
    });
    click(cx, "toy-send-beta".into());
    until(cx, "the Send drawer", |cx| {
        cx.debug_bounds("send-go").is_some()
    });
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let aimed = page.read_with(cx, |p, _| p.send.targets.first().cloned());
    assert_eq!(
        aimed,
        Some(Key {
            node: running.node.clone(),
            user: String::new(),
            name: "beta".into()
        }),
        "alpha has the focus; the ask names beta"
    );
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// The session an ask names has gone: Send opens with no target and asks
/// for one, rather than sending to the focused session (ahjo-x3w).
#[gpui::test]
fn an_ask_whose_named_session_has_gone_asks_for_a_target(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-page-target-gone") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "target-gone", cx);
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    tmux(&running, &["kill-session", "-t", "beta"]);
    until(cx, "beta gone from the list", |cx| {
        page.read_with(cx, |p, _| !p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    click(cx, "tab-toy".into());
    until(cx, "the toy page to show", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("toy")
    });
    click(cx, "toy-send-beta".into());
    until(cx, "the Send drawer", |cx| {
        cx.debug_bounds("send-go").is_some()
    });
    assert!(
        page.read_with(cx, |p, _| p.send.targets.is_empty()),
        "alpha has the focus, but the ask named beta"
    );
    assert!(cx.debug_bounds("send-aimed-none").is_some(), "it asks");
    // Send with no target goes nowhere: it asks again.
    click(cx, "send-go".into());
    assert!(page.read_with(cx, |p, _| !is_sending(p)));
    assert!(cx.debug_bounds("send-go").is_some(), "Send stays open");
    // The focused session's pane did not get the reference: a marker sent
    // after it arrives alone.
    tmux(
        &running,
        &["send-keys", "-t", "alpha", "echo after-$((1+1))", "Enter"],
    );
    until(cx, "the marker in alpha", |_| {
        tmux(&running, &["capture-pane", "-p", "-t", "alpha"]).contains("after-2")
    });
    assert!(!tmux(&running, &["capture-pane", "-p", "-t", "alpha"]).contains("sent-42"));
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// What another page shows in the window's panel.
struct Note(gpui::FocusHandle);

impl Render for Note {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .debug_selector(|| "toy-note".into())
            .track_focus(&self.0)
            .size_full()
            .child("beside")
    }
}

impl PanelView for Note {
    fn label(&self, _: &gpui::App) -> gpui::SharedString {
        "Note".into()
    }
    fn head(&mut self, _: &mut Window, _: &mut Context<Self>) -> gpui::AnyElement {
        div().child("Note").into_any_element()
    }
    fn focus(&self, _: &gpui::App) -> Option<gpui::FocusHandle> {
        Some(self.0.clone())
    }
}

#[gpui::test]
fn other_pages_read_the_sessions_and_open_views_beside_them(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-page-shared") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "shared", cx);
    let toy = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    let sessions = cx
        .update(|_, cx| toy.model::<SessionList>(cx))
        .expect("the hub");
    let listed = sessions.read_with(cx, |l, _| {
        l.sessions
            .iter()
            .map(|s| format!("{}/{}", s.node, s.name))
            .collect::<Vec<_>>()
    });
    assert!(
        listed.contains(&format!("{}/alpha", running.node)),
        "{listed:?}"
    );
    assert!(cx.debug_bounds("panel-right").is_none());
    let note = cx.update(|_, cx| cx.new(|cx| Note(cx.focus_handle())));
    cx.update(|_, cx| toy.show_panel(Panel::new("note", note.clone()), cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("toy-note").is_some(), "drawn in the panel");
    cx.update(|window, cx| window.focus(&note.read(cx).0.clone(), cx));
    cx.update(|_, cx| toy.close_panel("note", cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("panel-right").is_none(), "closed");
    // The view lives on, holding the focus; the terminal takes it back.
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    assert!(cx.update(|window, cx| page.read(cx).term_focus.is_focused(window)));
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// The session in focus, which other pages read (a plugin's page is told
/// it, ADR 0007), follows the keyboard as well as the pointer: a window
/// added and focused by its chord shows none, and Ctrl+Tab back to alpha's
/// window names alpha again.
#[gpui::test]
fn the_session_in_focus_follows_the_keyboard(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-page-focus") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "focus", cx);
    let toy = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    let sessions = cx
        .update(|_, cx| toy.model::<SessionList>(cx))
        .expect("the hub");
    let focused = |cx: &mut VisualTestContext| {
        sessions.read_with(cx, |l, _| l.focused.as_ref().map(|f| f.name.clone()))
    };
    until(cx, "alpha in focus", |cx| {
        focused(cx).as_deref() == Some("alpha")
    });
    cx.simulate_keystrokes("ctrl-shift-=");
    until(cx, "the new empty window in focus", |cx| {
        focused(cx).is_none()
    });
    cx.simulate_keystrokes("ctrl-tab");
    until(cx, "alpha in focus again", |cx| {
        focused(cx).as_deref() == Some("alpha")
    });
    // The second window shows beta; the keyboard moves between the two.
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let beta = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "beta".into(),
    };
    cx.update(|window, cx| page.update(cx, |p, cx| p.attach(beta, 1, window, cx)));
    until(cx, "beta, attached in the second window, in focus", |cx| {
        focused(cx).as_deref() == Some("beta")
    });
    cx.simulate_keystrokes("ctrl-tab");
    until(cx, "alpha in focus by the keyboard", |cx| {
        focused(cx).as_deref() == Some("alpha")
    });
    cx.simulate_keystrokes("ctrl-tab");
    until(cx, "beta in focus by the keyboard", |cx| {
        focused(cx).as_deref() == Some("beta")
    });
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// Every way into the window's one panel makes the windows squeeze, tmux
/// windows included, and gives them their width back as it closes by its
/// Close, Escape or its key; the terminal has the keyboard back. Only one
/// content shows at a time, and a picture shows in it. What lies over the
/// windows (Overview) and what an agent's `ahjo view open` brings forward
/// leave every session at the size it had.
#[gpui::test]
fn every_way_into_the_panel_squeezes_the_windows_and_gives_them_back(cx: &mut TestAppContext) {
    let Some(running) = start_config("terminals-opened-size", false, false, true, false) else {
        return;
    };
    let picture = running.fixture.join("plan.svg");
    std::fs::write(
        &picture,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#c33"/></svg>"##,
    )
    .unwrap();
    let (shell, cx, settings) = open_pages_with_alpha(
        &running,
        "opened-size",
        // Files and Work answer what a session prints, before the toy.
        &[terminals, ahjo_files_app::build, ahjo_issue_app::build, toy],
        cx,
    );
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    let toy = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let width = || -> usize {
        tmux(
            &running,
            &["display-message", "-p", "-t", "alpha", "#{window_width}"],
        )
        .trim()
        .parse()
        .expect("a width")
    };
    // A new grid is sent once it has held a moment, on the test's clock.
    // The size is the one the page asked for: until tmux has taken it, the
    // screen the page shows and tmux agree on the old one.
    let sized = |cx: &mut VisualTestContext, what: &str| {
        until(cx, what, |cx| {
            cx.executor().advance_clock(Duration::from_millis(100));
            let asked = page.read_with(cx, |p, _| {
                let at = p.slot_pane(0).filter(|_| p.resizing.is_empty())?;
                let claimed = p.fleet.claimed(&at.node, at.pane)?;
                Some(claimed.cols as usize)
            });
            asked == Some(width())
        });
    };
    sized(cx, "alpha sized to its window");
    let whole = width();
    let term_focused = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| page.read(cx).term_focus.is_focused(window))
    };
    let focus_term = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let focus = page.read(cx).term_focus.clone();
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
    };
    // `content` opens in the one panel, alone, and alpha squeezes.
    let opened = |cx: &mut VisualTestContext, content: &'static str, what: &str| {
        until(cx, what, |cx| {
            cx.debug_bounds(content).is_some() && cx.debug_bounds("panel-right").is_some()
        });
        assert!(cx.debug_bounds("panel-left").is_none(), "one panel: {what}");
        let panel = cx.debug_bounds("panel-right").expect("the panel");
        let window = cx.debug_bounds("window-0").expect("alpha's window");
        assert!(
            window.right() <= panel.left() + px(1.),
            "{what} covers no window: {window:?} {panel:?}"
        );
        until(cx, &format!("alpha squeezed beside {what}"), |cx| {
            cx.executor().advance_clock(Duration::from_millis(100));
            width() < whole
        });
        sized(cx, &format!("alpha sized beside {what}"));
    };
    let closed = |cx: &mut VisualTestContext, what: &str| {
        until(cx, &format!("the panel closed: {what}"), |cx| {
            cx.debug_bounds("panel-right").is_none()
        });
        until(cx, &format!("alpha's width back after {what}"), |cx| {
            cx.executor().advance_clock(Duration::from_millis(100));
            width() == whole
        });
        sized(cx, &format!("alpha sized after {what}"));
        assert!(
            term_focused(cx),
            "the terminal has the keyboard after {what}"
        );
    };

    // Overview lies over the windows and changes no size.
    cx.simulate_keystrokes("ctrl-shift-m");
    cx.run_until_parked();
    assert!(cx.debug_bounds("overview-grid").is_some(), "Overview drawn");
    sized(cx, "with Overview open");
    assert_eq!(width(), whole, "Overview resized alpha");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("overview-grid").is_none(),
        "Esc closed Overview"
    );

    // Another page's view, shown from elsewhere: the keyboard stays in the
    // terminal; the panel's name takes it away.
    assert!(term_focused(cx));
    let note = cx.update(|_, cx| cx.new(|cx| Note(cx.focus_handle())));
    cx.update(|_, cx| toy.show_panel(Panel::new("note", note), cx));
    opened(cx, "toy-note", "a view from another page");
    assert!(
        term_focused(cx),
        "a view from elsewhere leaves the keyboard"
    );
    click(cx, "panel-name-0".into());
    closed(cx, "the panel's name");

    // Send (Ctrl+Shift+Enter): Escape closes it.
    cx.simulate_keystrokes("ctrl-shift-enter");
    opened(cx, "send-drawer", "Send");
    cx.simulate_keystrokes("escape");
    closed(cx, "Escape in Send");

    // The output search (Ctrl+Shift+F): its key closes it.
    cx.simulate_keystrokes("ctrl-shift-f");
    opened(cx, "find-drawer", "the output search");
    cx.simulate_keystrokes("ctrl-shift-f");
    closed(cx, "Ctrl+Shift+F again");

    // Files (Ctrl+Shift+I), and Send opened from it: it stands under Files,
    // and closed it leaves them.
    cx.simulate_keystrokes("ctrl-shift-i");
    opened(cx, "files-list", "Files");
    cx.simulate_keystrokes("ctrl-shift-enter");
    opened(cx, "send-drawer", "Send under Files");
    assert!(cx.debug_bounds("files-list").is_some(), "Files stay");
    click(cx, "panel-under-close".into());
    opened(cx, "files-list", "Files after Send");
    assert!(cx.debug_bounds("send-drawer").is_none());
    cx.simulate_keystrokes("ctrl-shift-i");
    closed(cx, "Ctrl+Shift+I in Files");

    // A picture the session printed, clicked: it shows in Files.
    let command = format!("printf '\\033[2J\\033[Hmade {}\\n'", picture.display());
    tmux(&running, &["send-keys", "-t", "alpha", &command, "Enter"]);
    let mut was = None;
    until(cx, "the printed picture drawn small, holding still", |cx| {
        let now = page.read_with(cx, |p, _| p.chips.borrow()[0].first().map(|c| c.bounds));
        now.is_some() && std::mem::replace(&mut was, now) == now
    });
    let chip = was.expect("the picture drawn small");
    cx.simulate_click(chip.center(), Modifiers::none());
    until(cx, "the picture asked for", |cx| {
        cx.debug_bounds("file-view-plan.svg").is_some()
    });
    opened(cx, "file-view-plan.svg", "a printed picture");
    until(cx, "the picture drawn", |cx| {
        cx.debug_bounds("files-picture")
            .is_some_and(|b| b.size.width > px(10.) && b.size.height > px(5.))
    });
    // Back in the terminal, Esc is the terminal's (agents need it) and the
    // picture stays.
    let window = cx.debug_bounds("window-0").expect("the window");
    cx.simulate_click(
        gpui::point(window.left() + px(20.), window.bottom() - px(20.)),
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert!(term_focused(cx));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("files-picture").is_some(),
        "Esc in the terminal leaves the picture"
    );
    // The shell took the Esc as a prefix; a fresh line for what follows.
    cx.simulate_keystrokes("ctrl-c");
    // The picture has a tab of its own: the key shows the Files list, with
    // the keyboard, and then hides the panel.
    cx.simulate_keystrokes("ctrl-shift-i");
    opened(cx, "files-list", "the list beside the picture's tab");
    assert!(!term_focused(cx));
    cx.simulate_keystrokes("ctrl-shift-i");
    closed(cx, "Ctrl+Shift+I");

    // Issues (Ctrl+Shift+J): its key closes it.
    focus_term(cx);
    cx.simulate_keystrokes("ctrl-shift-j");
    opened(cx, "issue-panel", "the Work panel");
    cx.simulate_keystrokes("ctrl-shift-j");
    closed(cx, "Ctrl+Shift+J again");

    // A work item the session printed, clicked: the panel's Close hides it.
    tmux(
        &running,
        &[
            "send-keys",
            "-t",
            "alpha",
            "printf '\\033[2J\\033[Hparvi-pnu.7\\n'",
            "Enter",
        ],
    );
    let item = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| {
            let text = p.window_text(0)?;
            let row = text.lines().position(|l| l.trim() == "parvi-pnu.7")?;
            let geo = p.geo.borrow()[0];
            let (origin, cell) = (geo.origin?, geo.cell?);
            Some(gpui::point(
                origin.x + cell.width * 3. + px(2.),
                origin.y + cell.height * row as f32 + px(2.),
            ))
        })
    };
    until(cx, "the work item printed", |cx| item(cx).is_some());
    let at = item(cx).expect("printed");
    cx.simulate_click(at, Modifiers::none());
    opened(cx, "issue-beside", "a printed work item");
    click(cx, "panel-name-0".into());
    closed(cx, "the panel's name, over the item");

    // A path the session printed, right-clicked: its menu copies it whole,
    // without the line after it.
    let line = "printf '\\033[2J\\033[H/srv/lamp/plan.md:12\\n'";
    tmux(&running, &["send-keys", "-t", "alpha", line, "Enter"]);
    let path = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| {
            let text = p.window_text(0)?;
            let printed = |l: &str| l.trim() == "/srv/lamp/plan.md:12";
            let row = text.lines().position(printed)?;
            let geo = p.geo.borrow()[0];
            let (origin, cell) = (geo.origin?, geo.cell?);
            Some(gpui::point(
                origin.x + cell.width * 3. + px(2.),
                origin.y + cell.height * row as f32 + px(2.),
            ))
        })
    };
    until(cx, "the path printed", |cx| path(cx).is_some());
    let at = path(cx).expect("printed");
    cx.simulate_mouse_down(at, gpui::MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, gpui::MouseButton::Right, Modifiers::none());
    until(cx, "the path's menu", |cx| {
        cx.debug_bounds("menu-label-Copy path").is_some()
    });
    click(cx, "menu-label-Copy path".into());
    until(cx, "the path copied", |cx| {
        cx.read_from_clipboard().and_then(|c| c.text()) == Some("/srv/lamp/plan.md".into())
    });

    // A diagram the session printed, clicked: its chip hides it.
    let command = "printf '\\033[2J\\033[Hflowchart LR\\n    A[Build] --> B[Test]\\n\\ndone\\n'";
    tmux(&running, &["send-keys", "-t", "alpha", command, "Enter"]);
    until(cx, "the diagram drawn small", |cx| {
        page.read_with(cx, |p, _| {
            p.chips.borrow()[0].len() == 1
                && p.window_text(0).is_some_and(|t| t.contains("flowchart"))
        })
    });
    let chip = |cx: &mut VisualTestContext| {
        let mut was = None;
        until(cx, "the diagram's chip holding still", |cx| {
            let now = page.read_with(cx, |p, _| p.chips.borrow()[0].first().map(|c| c.bounds));
            now.is_some() && std::mem::replace(&mut was, now) == now
        });
        was.expect("the chip").center()
    };
    let at = chip(cx);
    cx.simulate_click(at, Modifiers::none());
    opened(cx, "diagram-beside", "a printed diagram");
    // The window narrowed beside the diagram: its chip moved with it.
    let at = chip(cx);
    cx.simulate_click(at, Modifiers::none());
    closed(cx, "the diagram's chip");

    // A page that `ahjo view open` asks for as a terminal has the keyboard
    // waits on its name, and the user's press brings it forward; the
    // windows are as they were when the terminals come back.
    let rt = tokio::runtime::Runtime::new().expect("a runtime");
    let path = picture.display().to_string();
    for (page_id, thing) in [
        ("files", vec!["--path", path.as_str()]),
        ("issue", vec!["--item", "parvi-pnu.7"]),
    ] {
        let args: Vec<String> = ["open", "--page", page_id]
            .into_iter()
            .chain(thing)
            .chain(["--json", "--node", &running.url])
            .map(str::to_string)
            .collect();
        let opened = rt.spawn(async move {
            let mut out = Vec::new();
            ahjo_node_kit::cli::run("view", &args, &mut out)
                .await
                .expect("the command runs")
        });
        until(cx, "ahjo view open answered", |_| opened.is_finished());
        assert_eq!(rt.block_on(opened).expect("its task"), 0, "{page_id}");
        assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("sessions"));
        click(cx, format!("tab-{page_id}"));
        cx.run_until_parked();
        assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some(page_id));
        assert_eq!(width(), whole, "with {page_id} shown by ahjo view open");
        let terminals = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("sessions", &[]));
        cx.update(|_, cx| terminals.show(cx));
        until(cx, "the terminals back", |cx| {
            shell.read_with(cx, |s, _| s.shown_page()) == Some("sessions")
        });
        sized(cx, &format!("the terminals back from {page_id}"));
        assert_eq!(width(), whole, "with the terminals back from {page_id}");
    }
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// What was asked of the node before this has reached tmux: the page has
/// waited longer than it ever does to ask for a size, and what then went
/// to `session` on the same link, by no act of the user, is on its screen.
fn all_asked_is_done(
    cx: &mut VisualTestContext,
    running: &Running,
    page: &Entity<Terminals>,
    session: &str,
) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static MARKS: AtomicUsize = AtomicUsize::new(100);
    for _ in 0..30 {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.run_until_parked();
    }
    let mark = MARKS.fetch_add(1, Ordering::Relaxed);
    let pane = tmux(
        running,
        &["display-message", "-p", "-t", session, "#{pane_id}"],
    );
    let pane: u32 = pane.trim().trim_start_matches('%').parse().expect("a pane");
    page.update(cx, |p, cx| {
        // The line being typed is given up first.
        let line = format!("\u{15}echo mark-$(({mark}+0))-\r");
        p.fleet.input(&running.node, pane, line.as_bytes());
        p.flush(cx);
    });
    until(cx, "the mark on the session's screen", |_| {
        tmux(running, &["capture-pane", "-p", "-t", session]).contains(&format!("mark-{mark}-"))
    });
}

/// The size of session `name`, by tmux's own account.
fn size_of(running: &Running, name: &str) -> String {
    let size = "#{window_width}x#{window_height}";
    let size = tmux(running, &["display-message", "-p", "-t", name, size]);
    size.trim().to_string()
}

/// A client of tmux's own in a session, as over SSH, at a size of its own.
struct Attached(std::process::Child);

impl Attached {
    fn to(running: &Running, session: &str, size: (u16, u16)) -> Self {
        use std::io::Write;
        let tmux = std::env::var_os("AHJO_TMUX").unwrap_or_else(|| "tmux".into());
        let mut child = std::process::Command::new(tmux)
            .arg("-S")
            .arg(&running.socket)
            .args(["-C", "attach-session", "-t", session])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("a client");
        let line = format!("refresh-client -C {},{}\n", size.0, size.1);
        let to = child.stdin.as_mut().expect("its input");
        to.write_all(line.as_bytes()).expect("it takes its size");
        Self(child)
    }
}

impl Drop for Attached {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A test's own tmux server, stopped where it is until this is dropped: it
/// answers nothing meanwhile.
struct Halted(String);

impl Halted {
    fn new(running: &Running) -> Self {
        let halted = Self(tmux(running, &["display-message", "-p", "#{pid}"]));
        halted.signal("-STOP");
        halted
    }

    fn signal(&self, signal: &str) {
        let sent = std::process::Command::new("kill")
            .args([signal, &self.0])
            .status();
        assert!(sent.expect("kill runs").success(), "{signal} {}", self.0);
    }
}

impl Drop for Halted {
    fn drop(&mut self) {
        self.signal("-CONT");
    }
}

/// The node lists alpha with nobody attached; someone attaches to it while
/// no app is connected, so no listing says so; an app opens with alpha in a
/// window. The list it gets first is the old one, and tmux answers nothing
/// newer until the window is drawn. Alpha keeps its size until the user
/// clicks.
#[gpui::test]
fn an_app_that_starts_leaves_a_session_someone_just_attached_to(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-just-attached") else {
        return;
    };
    let rt = tokio::runtime::Runtime::new().expect("a runtime");
    let mut out = Vec::new();
    let args = ["list", "--node", &running.url].map(String::from);
    let listed = rt.block_on(ahjo_node_kit::cli::run("session", &args, &mut out));
    assert_eq!(listed.expect("the command runs"), 0);
    let _attached = Attached::to(&running, "alpha", (91, 23));
    until_sized(&running, "alpha", "91x23");

    let mut workspace = ahjo_terminals_app::store::workspace::Workspace::default();
    let alpha = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "alpha".into(),
    };
    workspace.bind_in(0, 0, alpha, None);
    let settings = ahjo_testkit::fresh_dir("just-attached-settings").join("app.json");
    let kept = json!({ "sessions": { "workspace": workspace } });
    std::fs::write(&settings, kept.to_string()).expect("the settings");

    let halted = Halted::new(&running);
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, path) = (running.url.clone(), settings.clone());
    let (_shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[terminals, toy], Some(url), Some(path), window, cx)
    });
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    until(cx, "alpha's window drawn from the first list", |cx| {
        page.read_with(cx, |p, _| p.slot_pane(0).is_some()) && cx.debug_bounds("window-0").is_some()
    });
    for _ in 0..5 {
        cx.executor().advance_clock(Duration::from_millis(100));
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    drop(halted);
    all_asked_is_done(cx, &running, &page, "alpha");
    assert_eq!(size_of(&running, "alpha"), "91x23", "the app opened");

    click(cx, "window-0".into());
    until(cx, "the size its window asks for", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        size_of(&running, "alpha") != "91x23"
    });
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// Waits for `session` to have `size`, by tmux's own account.
fn until_sized(running: &Running, session: &str, size: &str) {
    let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(15));
    while size_of(running, session) != size {
        assert!(Instant::now() < deadline, "{session} never had {size}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// A window sizes its session only by the user's own act. A second app that
/// opens on the same windows, a link that comes back and a command that
/// shows Sessions leave the size to the app that has it, also when the user
/// changed the window's room meanwhile; a click, typing or showing Sessions
/// takes it. A session that no app sizes gets its window's size at once.
#[gpui::test]
fn a_session_changes_size_by_the_users_act_alone(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-whose-size") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "whose-size", cx);
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let claims = |cx: &mut VisualTestContext, page: &Entity<Terminals>, window: usize| {
        page.read_with(cx, |p, _| {
            let at = p.slot_pane(window).filter(|_| p.resizing.is_empty())?;
            let claimed = p.fleet.claimed(&at.node, at.pane)?;
            Some(format!("{}x{}", claimed.cols, claimed.rows))
        })
    };
    let sized_by = |cx: &mut VisualTestContext, page: &Entity<Terminals>, window: usize| {
        let name = ["alpha", "beta"][window];
        until(cx, "the size its window asks for", |cx| {
            cx.executor().advance_clock(Duration::from_millis(100));
            claims(cx, page, window).is_some_and(|size| size == size_of(&running, name))
        });
        size_of(&running, name)
    };
    all_asked_is_done(cx, &running, &page, "alpha");
    let first = sized_by(cx, &page, 0);
    let free = size_of(&running, "beta");

    // A second app, whose windows hold alpha, and beta, which nobody sizes.
    let beta = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "beta".into(),
    };
    page.update(cx, |p, cx| p.save(cx));
    shell.update(cx, |s, cx| assert!(s.saved(cx)));
    let text = std::fs::read_to_string(&settings).expect("the settings");
    let mut theirs: Value = serde_json::from_str(&text).expect("they read");
    let workspace = page.read_with(cx, |p, _| {
        let mut ws = p.settings.workspace.clone();
        ws.bind_in(0, 1, beta.clone(), None);
        ws.set_windows(0, 2);
        ws.focus = 0;
        ws
    });
    fn put(value: &mut Value, workspace: &Value) -> bool {
        let Some(map) = value.as_object_mut() else {
            return false;
        };
        if let Some(kept) = map.get_mut("workspace") {
            *kept = workspace.clone();
            return true;
        }
        map.values_mut().any(|v| put(v, workspace))
    }
    let workspace = serde_json::to_value(workspace).expect("it writes");
    assert!(put(&mut theirs, &workspace), "{theirs}");
    let folder = ahjo_testkit::fresh_dir("ahjo-second-app");
    let path = folder.join("app.json");
    std::fs::write(&path, theirs.to_string()).expect("their settings");
    let mut app = TestAppContext::clone(cx);
    let url = running.url.clone();
    let (second_shell, other) = app.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[terminals, toy], Some(url), Some(path), window, cx)
    });
    other.simulate_resize(gpui::size(px(1000.), px(700.)));
    let second = PAGE.with(|p| p.borrow().clone()).expect("the second page");
    assert!(second != page);
    until(other, "alpha in the second app", |cx| {
        second.read_with(cx, |p, _| {
            p.window_text(0).is_some_and(|t| !t.trim().is_empty())
        })
    });
    assert_ne!(sized_by(other, &second, 1), free, "nobody sized beta");
    all_asked_is_done(other, &running, &second, "alpha");
    assert_eq!(size_of(&running, "alpha"), first, "a second app opened");

    // The user clicks alpha there.
    click(other, "window-0".into());
    let small = sized_by(other, &second, 0);
    assert_ne!(small, first);

    // The first app's link comes back.
    let node = ahjo_core::NodeId(running.node.clone());
    cx.update(|window, cx| {
        page.update(cx, |p, cx| {
            p.link_changed(&node, Some(LinkState::Connecting), window, cx);
            p.link_changed(&node, Some(LinkState::Open), window, cx);
            p.sync(cx);
        })
    });
    tmux(&running, &["new-session", "-d", "-s", "gamma"]);
    until(cx, "the sessions listed again", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "gamma"))
    });
    all_asked_is_done(cx, &running, &page, "alpha");
    assert_eq!(size_of(&running, "alpha"), small, "a link came back");

    // On another page the user makes the window lower; a command shows
    // Sessions there.
    click(cx, "tab-toy".into());
    cx.simulate_resize(gpui::size(px(1300.), px(800.)));
    let command = |cx: &mut VisualTestContext| {
        let mut body = 7u32.to_le_bytes().to_vec();
        body.extend(br#"{"do":"open","page":"sessions"}"#);
        let (node, kind) = (node.clone(), ahjo_core::view::COMMAND);
        shell.update(cx, |s, cx| {
            let frame = ahjo_app_kit::hub::HubEvent::Frame { node, kind, body };
            s.hub().update(cx, |_, cx| cx.emit(frame));
        });
        cx.run_until_parked();
        assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("sessions"));
    };
    command(cx);
    all_asked_is_done(cx, &running, &page, "alpha");
    assert_eq!(
        size_of(&running, "alpha"),
        small,
        "a command showed Sessions"
    );

    // The user shows Sessions; then the other app takes it by a click, and
    // this one by typing.
    click(cx, "tab-toy".into());
    click(cx, "tab-sessions-0".into());
    let shown = sized_by(cx, &page, 0);
    assert!(shown != small && shown != first, "{shown}");
    let told = |cx: &mut VisualTestContext, page: &Entity<Terminals>, size: &str| {
        until(cx, "the other app's size on the screen", |cx| {
            page.read_with(cx, |p, _| {
                let at = p.slot_pane(0).expect("alpha");
                let screen = p.fleet.screen(&at.node, at.pane).expect("its screen");
                let s = screen.lock();
                format!("{}x{}", s.cols, s.rows) == size
            })
        });
    };
    // An app claims its size again at most once a second.
    let may_claim = |cx: &mut VisualTestContext, page: &Entity<Terminals>| {
        until(cx, "a second since its last claim", |cx| {
            page.read_with(cx, |p, _| {
                let at = p.slot_pane(0).expect("alpha");
                let claimed = p.fleet.claimed(&at.node, at.pane).expect("a claim");
                claimed.at.elapsed() > Duration::from_secs(1)
            })
        });
    };
    told(other, &second, &shown);
    may_claim(other, &second);
    click(other, "window-0".into());
    until(other, "the second app's size again", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        size_of(&running, "alpha") == small
    });
    told(cx, &page, &small);
    may_claim(cx, &page);

    // The pointer over it and the wheel, both of which its program hears,
    // and typing in Peek take nothing.
    let hears = "printf '\\033[?1003h'; cat";
    tmux(&running, &["send-keys", "-t", "alpha", hears, "Enter"]);
    until(cx, "a program that hears the pointer", |cx| {
        page.read_with(cx, |p, _| {
            let at = p.slot_pane(0).expect("alpha");
            let screen = p.fleet.screen(&at.node, at.pane).expect("its screen");
            let mode = screen.lock().mode();
            mode.intersects(alacritty_terminal::term::TermMode::MOUSE_MODE)
        })
    });
    let over = cx.debug_bounds("window-0").expect("its window").center();
    cx.simulate_mouse_move(over, None, Modifiers::none());
    cx.simulate_event(gpui::ScrollEvent {
        position: over,
        delta: gpui::ScrollDelta::Lines(gpui::point(0., 3.)),
        ..Default::default()
    });
    all_asked_is_done(cx, &running, &page, "gamma");
    assert_eq!(
        size_of(&running, "alpha"),
        small,
        "the pointer and the wheel"
    );
    let alpha = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "alpha".into(),
    };
    cx.update(|window, cx| page.update(cx, |p, cx| p.open_peek(alpha, window, cx)));
    cx.run_until_parked();
    assert!(page.read_with(cx, |p, cx| p.peek_has_keys(cx)));
    cx.simulate_input("y");
    all_asked_is_done(cx, &running, &page, "gamma");
    assert_eq!(size_of(&running, "alpha"), small, "typing in Peek");
    click(cx, "peek-close".into());
    until(cx, "Peek closed", |cx| cx.debug_bounds("peek").is_none());
    cx.simulate_input("x");
    until(cx, "the first app's size by typing", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        size_of(&running, "alpha") == shown
    });

    // The first app's user has beta beside alpha and sizes it. The second
    // app's link comes back, and its user acts before the sessions are
    // painted there: that is no act on beta.
    page.update(cx, |p, cx| {
        p.settings.workspace.bind_in(0, 1, beta.clone(), None);
        p.settings.workspace.set_windows(0, 2);
        p.sync(cx);
        cx.notify();
    });
    until(cx, "beta beside alpha", |cx| {
        page.read_with(cx, |p, _| p.slot_pane(1).is_some())
    });
    cx.run_until_parked();
    click(cx, "window-1".into());
    let theirs = sized_by(cx, &page, 1);
    other.update(|window, cx| {
        second.update(cx, |p, cx| {
            p.link_changed(&node, Some(LinkState::Connecting), window, cx);
            p.link_changed(&node, Some(LinkState::Open), window, cx);
            p.sync(cx);
        });
        let hub = second_shell.read(cx).hub().clone();
        hub.update(cx, |h, _| h.act_in_panel(None));
    });
    tmux(&running, &["new-session", "-d", "-s", "delta"]);
    until(other, "the sessions listed again there", |cx| {
        second.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "delta"))
    });
    all_asked_is_done(other, &running, &second, "gamma");
    assert_eq!(size_of(&running, "beta"), theirs, "an act before the list");
    drop(second_shell);
    let _ = std::fs::remove_dir_all(folder);
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// Only the user's own acts change a terminal's size. What an agent opens
/// in the hidden panel waits there: the session keeps its size and the
/// terminal the keyboard, and the panel's name has a mark; a press on it
/// shows what waits. In the open panel it shows at once. The user's own
/// Send, pressed in another app, opens the panel.
#[gpui::test]
fn what_an_agent_opens_leaves_the_terminals_their_size(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-agent-opens") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "agent-opens", cx);
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let toy = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    let width = || -> usize {
        let args = ["display-message", "-p", "-t", "alpha", "#{window_width}"];
        tmux(&running, &args).trim().parse().expect("a width")
    };
    // tmux has the grid the page asked for, and none waits to be asked.
    let sized = |cx: &mut VisualTestContext, what: &str| -> usize {
        for _ in 0..10 {
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
        }
        until(cx, what, |cx| {
            cx.executor().advance_clock(Duration::from_millis(100));
            let asked = page.read_with(cx, |p, _| {
                let at = p.slot_pane(0).filter(|_| p.resizing.is_empty())?;
                Some(p.fleet.claimed(&at.node, at.pane)?.cols as usize)
            });
            asked == Some(width())
        });
        width()
    };
    let has_keys = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| page.read(cx).term_focus.is_focused(window))
    };
    let drawn = |cx: &mut VisualTestContext, name: &'static str| cx.debug_bounds(name).is_some();
    let rt = tokio::runtime::Runtime::new().expect("a runtime");
    // `view_send` as a command, or as the user's press in another app.
    let send = |cx: &mut VisualTestContext, text: &str, by_user: bool| {
        let mut params = json!({ "name": "view_send", "arguments": { "text": text } });
        if by_user {
            params["_meta"][ahjo_core::view::BY_USER] = json!(true);
        }
        let call = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": params
        });
        let client = ahjo_node_kit::NodeClient::new(Some(&running.url)).unwrap();
        let sent = rt.spawn(async move {
            let post = axum::http::Method::POST;
            client
                .request(post, "/mcp", Some(call), None)
                .await
                .unwrap()
                .0
        });
        until(cx, "view_send answered", |_| sent.is_finished());
        let answer = rt.block_on(sent).unwrap();
        assert_eq!(answer["result"]["isError"], false, "{answer}");
    };
    let whole = sized(cx, "alpha sized to its window");
    assert!(has_keys(cx));

    // A tab, and Send with a text, while the panel is hidden.
    let note = cx.update(|_, cx| cx.new(|cx| Note(cx.focus_handle())));
    let shows = cx.update(|_, cx| toy.offer_panel(Panel::new("note", note.clone()), cx));
    assert!(!shows);
    send(cx, "brain page a.md", false);
    until(cx, "something new waits", |cx| drawn(cx, "panel-news-0"));
    assert_eq!(sized(cx, "with both waiting"), whole);
    assert!(!drawn(cx, "panel-right") && has_keys(cx));

    // The user opens the panel: both are there, and the mark goes.
    click(cx, "panel-name-0".into());
    until(cx, "what waited", |cx| {
        drawn(cx, "toy-note") && drawn(cx, "send-drawer")
    });
    let reference = page.read_with(cx, |p, _| p.send.reference.clone());
    assert_eq!(reference.as_deref(), Some("brain page a.md"));
    assert!(!drawn(cx, "panel-news-0"));
    let beside = sized(cx, "beside the panel");
    assert!(beside < whole);

    // Open, it shows what an agent opens, at the size it has.
    click(cx, "panel-under-close".into());
    until(cx, "Send closed", |cx| !drawn(cx, "send-drawer"));
    click(cx, "window-0".into());
    assert!(has_keys(cx));
    send(cx, "brain page b.md", false);
    until(cx, "Send in the open panel", |cx| drawn(cx, "send-drawer"));
    assert!(has_keys(cx), "the keyboard stays in the terminal");
    assert_eq!(sized(cx, "with Send in the open panel"), beside);
    click(cx, "panel-under-close".into());
    click(cx, "panel-name-0".into());
    until(cx, "the panel away", |cx| !drawn(cx, "panel-right"));
    assert_eq!(sized(cx, "with the panel away"), whole);

    // Send opened by the user for a session is that one's; what waits is
    // listed there, and nothing but a press shows it.
    send(cx, "brain page c.md", false);
    until(cx, "Send waits", |cx| drawn(cx, "panel-news-0"));
    send(cx, "brain page e.md", false);
    click(cx, "panel-name-0".into());
    let hands_over = |cx: &mut VisualTestContext, reference: &str| {
        page.read_with(cx, |p, _| p.send.reference.as_deref() == Some(reference))
    };
    until(cx, "the first in Send", |cx| drawn(cx, "send-drawer"));
    assert!(hands_over(cx, "brain page c.md") && drawn(cx, "send-more"));
    open_send_for(&running, "beta", cx);
    cx.simulate_input("to be");
    let theirs = page.read_with(cx, |p, _| p.send.reference.clone());
    send(cx, "brain page f.md", false);
    until(cx, "both listed", |cx| drawn(cx, "send-show-1"));
    cx.simulate_input("ta");
    assert!(send_shows(cx, "beta", "to beta"));
    page.read_with(cx, |p, _| assert_eq!(p.send.reference, theirs));
    cx.simulate_keystrokes("escape");
    until(cx, "Send closed", |cx| !drawn(cx, "send-drawer"));
    open_send_for(&running, "beta", cx);
    assert!(send_shows(cx, "beta", "to beta"));
    click(cx, "send-show-0".into());
    until(cx, "it in Send", |cx| hands_over(cx, "brain page e.md"));
    // What was being written waits in its place.
    click(cx, "send-show-1".into());
    until(cx, "beta's again", |cx| send_shows(cx, "beta", "to beta"));
    click(cx, "send-throw-0".into());
    click(cx, "send-throw-1".into());
    cx.simulate_keystrokes("ctrl-a backspace escape");
    until(cx, "Send closed", |cx| !drawn(cx, "send-drawer"));
    assert!(!drawn(cx, "panel-news-0"), "nothing waits");
    click(cx, "panel-name-0".into());
    until(cx, "the panel away again", |cx| !drawn(cx, "panel-right"));

    // Not seen yet, it is listed in the Send the user opens for another.
    send(cx, "brain page h.md", false);
    until(cx, "it waits", |cx| drawn(cx, "panel-news-0"));
    open_send_for(&running, "beta", cx);
    assert!(send_shows(cx, "beta", "") && drawn(cx, "send-show-0"));
    click(cx, "send-show-0".into());
    until(cx, "it in Send", |cx| hands_over(cx, "brain page h.md"));
    // Seen, it is done with.
    cx.simulate_keystrokes("escape");
    until(cx, "Send closed", |cx| !drawn(cx, "send-drawer"));
    assert!(!drawn(cx, "panel-news-0"));

    // The user's own press in another app says so.
    send(cx, "brain page d.md", true);
    until(cx, "the user's Send", |cx| drawn(cx, "send-drawer"));
    assert!(sized(cx, "beside the user's Send") < whole);

    // One that comes while a send is on its way waits like any other.
    page.update(cx, |p, cx| p.send_launching(0, cx));
    send(cx, "brain page g.md", false);
    until(cx, "Send says it waits", |cx| drawn(cx, "send-show-0"));
    // The send came to nothing, and is there again.
    page.update(cx, |p, cx| p.send_launched("", 0, None, cx));
    until(cx, "it in Send", |cx| hands_over(cx, "brain page d.md"));
    assert!(drawn(cx, "send-show-0") && !drawn(cx, "send-show-1"));
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// A notice that offers Peek goes as Peek is pressed, and not only when its
/// time is up: it would stand over the corner of what it opened.
#[gpui::test]
fn a_notice_goes_as_its_peek_is_pressed(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-notice-peek") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "notice-peek", cx);
    let rt = tokio::runtime::Runtime::new().expect("a runtime");
    // Typing in alpha, so beta is offered and not opened.
    cx.simulate_input("echo half");
    let args = ["open", "--page", "sessions", "--session", "beta", "--node"];
    let mut args = args.map(String::from).to_vec();
    args.push(running.url.clone());
    let opened = rt.spawn(async move {
        let done = ahjo_node_kit::cli::run("view", &args, &mut Vec::new()).await;
        done.expect("the command runs")
    });
    until(cx, "beta offered", |cx| {
        cx.debug_bounds("status-action").is_some()
    });
    assert_eq!(rt.block_on(opened).expect("its task"), 0);
    // However slow this machine is, its time is not up.
    shell.update(cx, |s, cx| {
        let frame = s.hub().read(cx).frame.clone();
        frame.update(cx, |f, _| {
            let said = f.status.as_mut().expect("it is said");
            said.at = std::time::SystemTime::now();
        })
    });
    click(cx, "status-action".into());
    until(cx, "beta in Peek", |cx| cx.debug_bounds("peek").is_some());
    let said = shell.read_with(cx, |s, cx| {
        let frame = s.hub().read(cx).frame.read(cx);
        frame.status.as_ref().map(|said| said.text.clone())
    });
    assert_eq!(said, None);
    assert!(cx.debug_bounds("status").is_none());
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// `ahjo view open` of a session changes no session's size, by tmux's own
/// account. While the user types in a terminal, or in Peek, it is offered:
/// its row and the page's name have a mark, which stays when the words on
/// the status line go, and a press on the name opens each in Peek. With
/// nobody typing it is in Peek at once, also when a hidden window holds it;
/// a second does not take that place. One that a window shows needs
/// nothing. The user's click on another page still opens the session
/// itself.
#[gpui::test]
fn a_command_that_opens_a_session_changes_no_size(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-command-opens") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "command-opens", cx);
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let sizes = || -> Vec<String> {
        let size = "#{window_width}x#{window_height}";
        let of = |name: &&str| tmux(&running, &["display-message", "-p", "-t", name, size]);
        ["alpha", "beta"].iter().map(of).collect()
    };
    let screen = |name: &str| tmux(&running, &["capture-pane", "-p", "-t", name]);
    tmux(&running, &["new-session", "-d", "-s", "gamma"]);
    let beta = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "beta".into(),
    };
    until(cx, "alpha sized to its window, beta listed", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        page.read_with(cx, |p, _| {
            let claimed = p.slot_pane(0).filter(|_| p.resizing.is_empty());
            let claimed = claimed.and_then(|at| p.fleet.claimed(&at.node, at.pane));
            let width = tmux(
                &running,
                &["display-message", "-p", "-t", "alpha", "#{window_width}"],
            );
            claimed.is_some_and(|c| c.cols.to_string() == width.trim())
                && p.fleet.session(&beta).is_some()
                && p.fleet.all.iter().any(|s| s.name == "gamma")
        })
    });
    let before = sizes();
    let rt = tokio::runtime::Runtime::new().expect("a runtime");
    let open = |cx: &mut VisualTestContext, name: &str| {
        let args = ["open", "--page", "sessions", "--session", name, "--node"];
        let mut args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        args.push(running.url.clone());
        let opened = rt.spawn(async move {
            let mut out = Vec::new();
            let done = ahjo_node_kit::cli::run("view", &args, &mut out).await;
            done.expect("the command runs")
        });
        until(cx, "ahjo view open answered", |_| opened.is_finished());
        assert_eq!(rt.block_on(opened).expect("its task"), 0, "{name}");
    };
    let peeked = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| p.peek.as_ref().map(|k| k.key.name.clone()))
    };

    let dot = |cx: &mut VisualTestContext, name: &str| {
        let row = format!("offered-{}::{name}", running.node);
        cx.debug_bounds(Box::leak(row.into_boxed_str())).is_some()
    };
    let on_name = |cx: &mut VisualTestContext| cx.debug_bounds("offered-sessions-0").is_some();
    let words_go = |cx: &mut VisualTestContext| {
        shell.update(cx, |s, cx| {
            let frame = s.hub().read(cx).frame.clone();
            frame.update(cx, |f, cx| {
                f.status.as_mut().expect("it is said").at -= ahjo_app_kit::frame::NOTICE_SHOWN;
                cx.notify();
            })
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("status-action").is_none());
    };

    // Has the keyboard and takes no typing, as a list does.
    let elsewhere = cx.update(|_, cx| cx.focus_handle());

    // No window holds beta, then a hidden one does.
    for is_bound in [false, true] {
        if is_bound {
            page.update(cx, |p, cx| {
                p.settings.workspace.bind_in(0, 1, beta.clone(), None);
                p.settings.workspace.set_windows(0, 1);
                p.settings.workspace.focus = 0;
                cx.notify();
            });
            cx.run_until_parked();
        }
        let windows = page.read_with(cx, |p, _| p.settings.workspace.clone());
        let word = if is_bound { "bound" } else { "free" };
        // Half a line is typed in alpha as the commands come.
        cx.simulate_input(&format!("echo {word}-on-$((4"));
        open(cx, "beta");
        open(cx, "gamma");
        until(cx, "both offered", |cx| dot(cx, "beta") && dot(cx, "gamma"));
        assert_eq!(peeked(cx), None);
        words_go(cx);
        assert!(dot(cx, "beta") && dot(cx, "gamma") && on_name(cx));
        cx.simulate_input("0+2))");
        cx.simulate_keystrokes("enter");
        until(cx, "the whole line in alpha", |_| {
            screen("alpha").contains(&format!("{word}-on-42"))
        });

        // A press on the page's name goes to the first.
        click(cx, "tab-sessions-0".into());
        until(cx, "beta in Peek", |cx| {
            cx.debug_bounds("peek-body").is_some()
        });
        assert_eq!(peeked(cx).as_deref(), Some("beta"));
        assert!(!dot(cx, "beta") && dot(cx, "gamma") && on_name(cx));
        // The Peek the user types in stays, and what is said moves no row.
        cx.simulate_input(&format!("echo {word}-in-$((4"));
        let peek = cx.debug_bounds("peek");
        open(cx, "gamma");
        cx.run_until_parked();
        assert_eq!(peeked(cx).as_deref(), Some("beta"));
        assert!(cx.debug_bounds("status-action").is_some());
        assert_eq!(cx.debug_bounds("peek"), peek, "what is said moves no row");
        cx.simulate_input("0+2))");
        cx.simulate_keystrokes("enter");
        until(cx, "the whole line in beta", |_| {
            screen("beta").contains(&format!("{word}-in-42"))
        });
        assert!(!screen("alpha").contains(&format!("{word}-in")));
        cx.simulate_keystrokes("shift-escape");
        until(cx, "Peek closed", |cx| cx.debug_bounds("peek").is_none());
        assert!(
            cx.update(|window, cx| page.read(cx).term_focus.is_focused(window)),
            "the keyboard is back in the terminal"
        );
        click(cx, "tab-sessions-0".into());
        until(cx, "gamma in Peek", |cx| {
            cx.debug_bounds("peek-body").is_some()
        });
        assert_eq!(peeked(cx).as_deref(), Some("gamma"));
        assert!(!dot(cx, "gamma") && !on_name(cx));
        cx.simulate_keystrokes("shift-escape");
        until(cx, "Peek closed again", |cx| {
            cx.debug_bounds("peek").is_none()
        });

        // With nobody typing it is in Peek at once, and stays there.
        cx.update(|window, cx| window.focus(&elsewhere, cx));
        cx.run_until_parked();
        open(cx, "beta");
        until(cx, "beta drawn in Peek", |cx| {
            cx.debug_bounds("peek-body").is_some()
        });
        open(cx, "gamma");
        cx.run_until_parked();
        assert_eq!(peeked(cx).as_deref(), Some("beta"));
        assert!(dot(cx, "gamma") && !dot(cx, "beta"));
        page.read_with(cx, |p, cx| assert!(!p.peek_has_keys(cx)));
        click(cx, "tab-sessions-0".into());
        until(cx, "gamma in Peek too", |cx| {
            peeked(cx).as_deref() == Some("gamma") && cx.debug_bounds("peek-body").is_some()
        });
        cx.simulate_keystrokes("shift-escape");
        until(cx, "Peek closed at last", |cx| {
            cx.debug_bounds("peek").is_none()
        });
        all_asked_is_done(cx, &running, &page, "alpha");
        assert_eq!(sizes(), before, "beta in Peek, bound: {is_bound}");
        let now = page.read_with(cx, |p, _| p.settings.workspace.clone());
        assert_eq!(now, windows, "the windows are as they were");
        click(cx, "window-0".into());
    }

    // The one a window shows needs no Peek and no offer.
    open(cx, "alpha");
    all_asked_is_done(cx, &running, &page, "alpha");
    assert_eq!(peeked(cx), None);
    assert!(!on_name(cx));
    assert_eq!(sizes(), before);

    // The user's click on another page opens beta itself, at its window's
    // size.
    let toy = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    let ask = Ask::Reveal {
        what: "session".into(),
        id: "beta".into(),
        node: None,
        part: None,
        beside: false,
    };
    cx.update(|_, cx| toy.ask(ask, cx)).unwrap();
    until(cx, "beta sized to its window", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        sizes()[1] != before[1]
    });
    assert_eq!(peeked(cx), None);

    // Both in view, a command for alpha leaves the typing in beta.
    let windows = page.read_with(cx, |p, _| p.settings.workspace.clone());
    assert_eq!((windows.windows().len(), windows.focus), (2, 1));
    cx.simulate_input("echo beside-$((4");
    open(cx, "alpha");
    cx.simulate_input("0+2))");
    cx.simulate_keystrokes("enter");
    until(cx, "the whole line in beta's window", |_| {
        screen("beta").contains("beside-42")
    });
    assert_eq!(peeked(cx), None);
    let now = page.read_with(cx, |p, _| p.settings.workspace.clone());
    assert_eq!(now, windows);
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// What lies over the windows takes every pointer event inside it: a
/// click, a middle click (a paste in a terminal), a wheel and the keys
/// typed after them reach no session under it, no window under it takes
/// the focus or starts reading back, and Esc after such a click closes
/// what was clicked. Held for the panel beside them (a view from another
/// page, Files, Work, Send, the output search), Overview, Peek and a
/// launcher too big for its window, each beside or over a live session. A
/// view opened from elsewhere leaves the keyboard in the terminal; what
/// opens by its key (Files, Work, Send) has it in its field, and closed
/// with Esc gives it back to the terminal.
#[gpui::test]
fn what_lies_over_the_windows_takes_every_click_inside_it(cx: &mut TestAppContext) {
    let Some(running) = start_config("terminals-over", false, false, true, false) else {
        return;
    };
    const MARK: &str = "overmark";
    // Before the pages open: they have the node list its files, and a find
    // answers from that list while it is new.
    std::fs::write(running.fixture.join(format!("{MARK}-note.txt")), "found\n").unwrap();
    let (shell, cx, settings) = open_pages_with_alpha(
        &running,
        "over",
        &[terminals, toy, ahjo_files_app::build, ahjo_issue_app::build],
        cx,
    );
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let beta = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "beta".into(),
    };
    // Alpha focused on the left, beta on the right where things open.
    cx.update(|_, cx| {
        page.update(cx, |p, cx| {
            p.settings.workspace.set_windows(0, 2);
            p.settings.workspace.bind_in(0, 1, beta.clone(), None);
            p.settings.workspace.focus = 0;
            p.sync(cx);
            cx.notify();
        })
    });
    until(cx, "beta's screen in the right window", |cx| {
        page.read_with(cx, |p, _| {
            p.window_text(1).is_some_and(|t| !t.trim().is_empty())
        })
    });
    let toy = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(format!("{MARK}-paste")));
    let untouched = |cx: &mut VisualTestContext, what: &str, focus: usize| {
        cx.run_until_parked();
        for session in ["alpha", "beta"] {
            let screen = tmux(&running, &["capture-pane", "-p", "-t", session]);
            assert!(
                !screen.contains(MARK),
                "{session} took input through {what}:\n{screen}"
            );
        }
        page.read_with(cx, |p, _| {
            assert_eq!(
                p.settings.workspace.focus, focus,
                "focused window after {what}"
            );
            assert!(p.histories.is_empty(), "no window reads back after {what}");
        });
        assert!(
            !cx.update(|window, cx| page.read(cx).term_focus.is_focused(window)),
            "the terminals took the keyboard through {what}"
        );
    };
    // Every kind of pointer event at `at`, then typing.
    let poke = |cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>, under: &'static str| {
        let over = cx.debug_bounds(under).expect(under);
        assert!(over.contains(&at), "{at:?} lies over {under} {over:?}");
        cx.simulate_click(at, Modifiers::none());
        cx.simulate_mouse_down(at, gpui::MouseButton::Middle, Modifiers::none());
        cx.simulate_mouse_up(at, gpui::MouseButton::Middle, Modifiers::none());
        cx.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Lines(gpui::point(0., 5.)),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        cx.simulate_input(MARK);
    };
    let inside =
        |b: gpui::Bounds<gpui::Pixels>| gpui::point(b.right() - px(24.), b.bottom() - px(24.));

    // The panel: a view opened from elsewhere leaves the keyboard in the
    // terminal; a click gives it the keyboard, and Esc closes it.
    let term_focused = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| page.read(cx).term_focus.is_focused(window))
    };
    assert!(term_focused(cx), "alpha's terminal has the keyboard");
    let note = cx.update(|_, cx| cx.new(|cx| Note(cx.focus_handle())));
    cx.update(|_, cx| toy.show_panel(Panel::new("note", note.clone()), cx));
    cx.run_until_parked();
    assert!(
        term_focused(cx),
        "a view opened from elsewhere leaves the keyboard in the terminal"
    );
    let beside = ahjo_testkit::app::held_still(cx, "toy-note");
    let window = cx.debug_bounds("window-1").expect("window 1");
    assert!(window.right() <= beside.left(), "the view covers no window");
    poke(cx, beside.center(), "toy-note");
    untouched(cx, "the panel", 0);
    assert!(
        cx.update(|window, cx| note.read(cx).0.is_focused(window)),
        "a click in the view gives it the keyboard"
    );
    cx.simulate_keystrokes("escape");
    until(
        cx,
        "Esc after a click in the view puts the panel away",
        |cx| cx.debug_bounds("panel-right").is_none(),
    );
    assert!(
        term_focused(cx),
        "closed, the terminal has the keyboard back"
    );

    // A panel opened by its key has the keyboard in its find. Files: Ctrl+Shift+O,
    // type, Enter opens the file found; Esc closes it.
    let cd = format!("cd {}", running.fixture.display());
    tmux(&running, &["send-keys", "-t", "alpha", &cd, "Enter"]);
    let sessions = cx
        .update(|_, cx| toy.model::<SessionList>(cx))
        .expect("the hub");
    until(cx, "alpha in the fixture folder", |cx| {
        sessions.read_with(cx, |l, _| {
            l.sessions.iter().any(|s| {
                s.name == "alpha" && s.cwd.as_deref() == Some(running.fixture.to_str().unwrap())
            })
        })
    });
    cx.simulate_keystrokes("ctrl-shift-o");
    until(cx, "the Files panel", |cx| {
        cx.debug_bounds("files-search").is_some()
    });
    cx.simulate_input(MARK);
    // The find waits for typing to pause.
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "the file found", |cx| {
        cx.debug_bounds(Box::leak(format!("hit-{MARK}-note.txt").into_boxed_str()))
            .is_some()
    });
    cx.simulate_keystrokes("enter");
    until(cx, "the file open in the panel", |cx| {
        cx.debug_bounds(Box::leak(
            format!("file-view-{MARK}-note.txt").into_boxed_str(),
        ))
        .is_some()
    });
    untouched(cx, "the Files panel's find", 0);
    cx.simulate_keystrokes("escape");
    until(cx, "Esc closed Files", |cx| {
        cx.debug_bounds("panel-right").is_none()
    });
    assert!(
        term_focused(cx),
        "Esc from Files gives the terminal the keyboard"
    );
    // Work: what is typed goes to its find, so the first Esc clears it and
    // the second closes the panel.
    {
        let (keys, drawn) = ("ctrl-shift-j", "issue-panel-search");
        cx.simulate_keystrokes(keys);
        until(cx, drawn, |cx| cx.debug_bounds(drawn).is_some());
        cx.simulate_input(MARK);
        untouched(cx, drawn, 0);
        cx.simulate_keystrokes("escape");
        cx.run_until_parked();
        assert!(
            shell.read_with(cx, |s, cx| s.hub().read(cx).panel_is_open()),
            "the first Esc cleared {drawn}, the panel stays"
        );
        cx.simulate_keystrokes("escape");
        until(cx, &format!("Esc closed {drawn}"), |cx| {
            cx.debug_bounds("panel-right").is_none()
        });
        assert!(
            term_focused(cx),
            "Esc from {drawn} gives the terminal the keyboard"
        );
    }

    // The layers, opened from the keyboard with the terminal focused.
    cx.update(|window, cx| {
        let focus = page.read(cx).term_focus.clone();
        window.focus(&focus, cx);
    });
    for (keys, drawn) in [
        ("ctrl-shift-enter", "send-drawer"),
        ("ctrl-shift-f", "find-drawer"),
        ("ctrl-shift-m", "overview-grid"),
    ] {
        cx.simulate_keystrokes(keys);
        cx.run_until_parked();
        let over = cx.debug_bounds(drawn).expect(drawn);
        // Overview's cards fill it and a click on one opens it: poke its
        // margin, which is the layer's own.
        let at = if drawn == "overview-grid" {
            let under = cx.debug_bounds("window-1").expect("window 1");
            let at = gpui::point(under.right() - px(2.), under.center().y);
            assert!(over.contains(&at), "{at:?} lies in Overview {over:?}");
            at
        } else {
            inside(over)
        };
        // Send and the search lie over no window: they made room for them.
        let under = if drawn != "overview-grid" {
            let window = cx.debug_bounds("window-1").expect("window 1");
            assert!(
                window.right() <= over.left(),
                "{drawn} {over:?} beside window 1 {window:?}, not over it"
            );
            drawn
        } else {
            "window-1"
        };
        poke(cx, at, under);
        untouched(cx, drawn, 0);
        cx.simulate_keystrokes("escape");
        until(cx, &format!("Esc closed {drawn}"), |cx| {
            cx.debug_bounds(drawn).is_none()
        });
        cx.update(|window, cx| {
            let focus = page.read(cx).term_focus.clone();
            window.focus(&focus, cx);
        });
    }

    // Peek is a terminal: what is done in it reaches the session it shows
    // (beta) and no window under it, and Escape is its program's.
    click(cx, format!("row-{}::beta", running.node));
    until(cx, "the peek", |cx| cx.debug_bounds("peek").is_some());
    let over = cx.debug_bounds("peek-body").expect("Peek's terminal");
    poke(cx, inside(over), "window-1");
    until(cx, "beta to take what was typed in Peek", |_| {
        tmux(&running, &["capture-pane", "-p", "-t", "beta"]).contains(MARK)
    });
    let alpha = tmux(&running, &["capture-pane", "-p", "-t", "alpha"]);
    assert!(!alpha.contains(MARK), "alpha took input through Peek");
    page.read_with(cx, |p, _| {
        assert_eq!(p.settings.workspace.focus, 0, "focused window after Peek");
        let windows = p.settings.workspace.windows().len();
        assert!(
            p.histories.keys().all(|w| *w >= windows),
            "no window reads back after Peek"
        );
    });
    assert!(
        !term_focused(cx),
        "the windows took the keyboard through Peek"
    );
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("peek").is_some(),
        "Esc is beta's, Peek stays"
    );
    cx.simulate_keystrokes("shift-escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("peek").is_none(), "Shift+Esc closed Peek");
    // Beta's prompt is clean again for what follows.
    tmux(&running, &["send-keys", "-t", "beta", "C-u"]);

    // A launcher too big for its window stays in it: its fields scroll
    // under its button, and beta's window beside it stays whole.
    cx.update(|_, cx| {
        page.update(cx, |p, cx| {
            p.settings.workspace.set_windows(0, 4);
            p.settings.workspace.focus = 3;
            cx.notify();
        })
    });
    until(cx, "the launcher in its window", |cx| {
        cx.debug_bounds("launch-3").is_some()
    });
    let window = cx.debug_bounds("window-3").expect("its window");
    let under = cx.debug_bounds("window-1").expect("beta's window");
    for part in ["launcher-fields-3", "launch-3"] {
        let b = cx.debug_bounds(part).expect(part);
        assert!(
            window.contains(&b.origin) && window.contains(&b.bottom_right()),
            "{part} {b:?} lies in its window {window:?}"
        );
        assert!(
            !b.intersects(&under),
            "{part} {b:?} leaves beta's window {under:?}"
        );
    }
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

#[gpui::test]
fn a_page_starts_a_session_in_a_folder_through_launch(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-page-launch") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "launch", cx);
    let toy = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    let sessions = cx
        .update(|_, cx| toy.model::<SessionList>(cx))
        .expect("the hub");
    let folder = folder_named(&settings, "alpha");
    // The suggested name is taken, so the session takes the next free one.
    let ask = Ask::Launch {
        node: NodeId(running.node.clone()),
        folder: folder.to_string(),
        issue: None,
    };
    cx.update(|_, cx| toy.ask(ask, cx))
        .expect("the Sessions page answers it");
    until(cx, "alpha-2 to be listed in the folder", |cx| {
        sessions.read_with(cx, |l, _| {
            l.sessions.iter().any(|s| {
                s.node == running.node
                    && s.name == "alpha-2"
                    && s.cwd.as_deref().is_some_and(|c| c.ends_with(&*folder))
            })
        })
    });
    // Its row's menu asks what shapes an agent in its folder; alpha-2 is a
    // shell, so the row says an agent started there.
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let key = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "alpha-2".into(),
    };
    until(cx, "alpha-2's folder known to the page", |cx| {
        page.read_with(cx, |p, _| {
            p.fleet
                .session(&key)
                .is_some_and(|s| s.cwd.as_deref().is_some_and(|c| c.ends_with(&*folder)))
        })
    });
    let sees = page.read_with(cx, |p, _| {
        p.row_menu(&key)
            .into_iter()
            .find(|r| r.label == "What an agent here sees")
            .expect("the row menu offers it")
            .run
            .unwrap()
    });
    ITEM_ASK.with(|slot| *slot.borrow_mut() = None);
    cx.update(|window, cx| sees(window, cx));
    cx.run_until_parked();
    match ITEM_ASK.with(|slot| slot.borrow().clone()) {
        Some(Ask::Reveal { what, id, node, .. }) => {
            assert_eq!(what, "agent");
            assert!(id.ends_with(&*folder), "{id} is alpha-2's folder");
            assert_eq!(node, Some(NodeId(running.node.clone())));
        }
        other => panic!("asked {other:?}"),
    }
    // So does scheduling a prompt, from the row's menu and the window's.
    let menus = page.read_with(cx, |p, _| [p.row_menu(&key), p.tile_menu(0, &key, 0)]);
    for menu in menus {
        let row = menu.into_iter().find(|r| r.label == "Schedule a prompt…");
        let schedule = row.expect("the menu offers it").run.unwrap();
        ITEM_ASK.with(|slot| *slot.borrow_mut() = None);
        cx.update(|window, cx| schedule(window, cx));
        cx.run_until_parked();
        match ITEM_ASK.with(|slot| slot.borrow().clone()) {
            Some(Ask::Reveal {
                what,
                id,
                node,
                part,
                beside,
            }) => {
                assert_eq!((what.as_str(), id.as_str()), ("new-prompt", "alpha-2"));
                assert!(beside, "the user stays with the session");
                assert_eq!(node, Some(NodeId(running.node.clone())));
                assert_eq!(part, None, "the node's own user");
            }
            other => panic!("asked {other:?}"),
        }
    }
    // A node the app does not know: the status line says why.
    let ask = Ask::Launch {
        node: NodeId("nowhere".into()),
        folder: "/".into(),
        issue: None,
    };
    cx.update(|_, cx| toy.ask(ask, cx))
        .expect("the Sessions page answers it");
    cx.run_until_parked();
    let said = shell.read_with(cx, |s, cx| {
        let status = s.hub().read(cx).frame.read(cx).status.clone();
        status.map(|s| (s.text, s.failure))
    });
    assert_eq!(
        said,
        Some((
            "Could not start a session in /: its node is not in the fleet".into(),
            true
        ))
    );
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// Its tmux server answers nothing until this is dropped.
fn hang(running: &Running) -> ahjo_testkit::warden::Warden {
    let pid = tmux(running, &["display-message", "-p", "#{pid}"]);
    // It goes on however the test ends.
    let hangs = ahjo_testkit::warden::Warden::new(r#"kill -CONT "$1""#, &[pid.as_ref()]);
    let stopped = std::process::Command::new("kill")
        .args(["-STOP", &pid])
        .status();
    assert!(stopped.unwrap().success());
    hangs
}

fn tmux(running: &Running, args: &[&str]) -> String {
    let out =
        std::process::Command::new(std::env::var_os("AHJO_TMUX").unwrap_or_else(|| "tmux".into()))
            .args(["-S", running.socket.to_str().unwrap()])
            .args(args)
            .output()
            .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// Waits for a launched session's window to take `grid`: tmux lists the
/// session the moment it exists, at its default size, and the launch sizes
/// it after that.
fn sized_to(cx: &mut VisualTestContext, running: &Running, session: &str, grid: (u16, u16)) {
    let want = format!("{}x{}", grid.0, grid.1);
    until(cx, &format!("{session} at {want}"), |_| {
        tmux(
            running,
            &[
                "display-message",
                "-p",
                "-t",
                session,
                "#{window_width}x#{window_height}",
            ],
        ) == want
    });
}

fn scroll_to_launch(cx: &mut VisualTestContext, scroll: &str) {
    let selector: &'static str = Box::leak(scroll.to_string().into_boxed_str());
    let point = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_event(gpui::ScrollEvent {
        position: point,
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-1000.))),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    cx.run_until_parked();
}

#[gpui::test]
fn legacy_completion_hook_settings_are_rewritten_on_load(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-hook-settings") else {
        return;
    };
    let path = ahjo_testkit::fresh_dir("hook-settings").join("app.json");
    std::fs::write(
        &path,
        serde_json::json!({
            "sessions": {
                "notify": false,
                "restarts": {
                    "old": {"id": "old", "folder": "/tmp", "harness": "codex",
                            "flags": "--search", "notify": true}
                }
            }
        })
        .to_string(),
    )
    .unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let settings_path = path.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[terminals], Some(url), Some(settings_path), window, cx)
    });
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    page.read_with(cx, |p, _| {
        assert!(!p.settings.install_completion_hooks);
        assert!(p.settings.restarts["old"].install_completion_hooks);
    });
    until(cx, "the old hook preferences rewritten", |cx| {
        cx.executor().advance_clock(Duration::from_millis(300));
        let saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let section = &saved["sessions"];
        section.get("notify").is_none()
            && section["install_completion_hooks"] == false
            && section["restarts"]["old"]["install_completion_hooks"] == true
            && section["restarts"]["old"].get("notify").is_none()
            && section["restarts"]["old"]["flags"] == "--search"
    });
    std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
}

#[gpui::test]
fn launches_use_each_tile_grid(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-sized-launches") else {
        return;
    };
    let settings = ahjo_testkit::fresh_dir("sized-settings").join("app.json");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let path = settings.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[terminals, toy], Some(url), Some(path), window, cx)
    });
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.update(|_, cx| {
        page.update(cx, |p, cx| {
            p.settings.workspace.set_windows(0, 4);
            cx.notify();
        })
    });
    until(cx, "four tile grids", |cx| {
        page.read_with(cx, |p, _| {
            p.launch_grids.borrow().iter().take(4).all(Option::is_some)
        })
    });
    for i in 0..4 {
        let grid = page.read_with(cx, |p, _| p.launch_grids.borrow()[i].unwrap());
        let button = format!("launch-{i}");
        let selector: &'static str = Box::leak(button.clone().into_boxed_str());
        // Only the focused empty window offers the launcher: a click on
        // another one brings it there.
        if i > 0 {
            click(cx, format!("empty-window-{i}"));
        }
        until(cx, &format!("launcher ready in tile {i}"), |cx| {
            cx.debug_bounds(selector).is_some()
        });
        // A quarter of the window is too short for the whole launcher: it
        // stays in its window, its button in sight there.
        let tile: &'static str = Box::leak(format!("window-{i}").into_boxed_str());
        until(cx, &format!("the launch button inside tile {i}"), |cx| {
            let (Some(tile), Some(button)) = (cx.debug_bounds(tile), cx.debug_bounds(selector))
            else {
                return false;
            };
            tile.contains(&button.origin) && tile.contains(&button.bottom_right())
        });
        click(cx, button);
        until(cx, &format!("session bound in tile {i}"), |cx| {
            page.read_with(cx, |p, _| p.settings.workspace.shown(i).is_some())
        });
        let name = page.read_with(cx, |p, _| {
            p.settings.workspace.shown(i).unwrap().key.name.clone()
        });
        assert_eq!(
            tmux(
                &running,
                &[
                    "display-message",
                    "-p",
                    "-t",
                    &name,
                    "#{window_width}x#{window_height}"
                ]
            ),
            format!("{}x{}", grid.0, grid.1)
        );
        until(cx, "terminal painted", |cx| {
            page.read_with(cx, |p, _| p.geo.borrow()[i].body.is_some())
        });
        let font = cx.update(|window, cx| {
            let p = page.read(cx);
            let geo = p.geo.borrow()[i];
            ahjo_terminals_app::term::paint::fit(
                window,
                geo.body.unwrap().size,
                grid.0 as usize,
                grid.1 as usize,
                p.settings.font_size,
            )
            .font_size
        });
        assert!(f32::from(font) >= 11.);
    }
    // All four panes must receive their screens without clicking a tile.
    until(cx, "all four newly launched screens", |cx| {
        page.read_with(cx, |p, _| {
            (0..4).all(|i| p.window_text(i).is_some_and(|text| !text.trim().is_empty()))
        })
    });
    let grid = page.read_with(cx, |p, _| {
        p.launch_grids.borrow()[p.settings.workspace.focus].unwrap()
    });
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    let folder = folder_named(&settings, "asked-size");
    cx.update(|_, cx| {
        host.ask(
            Ask::Launch {
                node: NodeId(running.node.clone()),
                folder,
                issue: None,
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "asked session", |_cx| {
        tmux(&running, &["list-sessions", "-F", "#{session_name}"])
            .lines()
            .any(|s| s == "asked-size")
    });
    sized_to(cx, &running, "asked-size", grid);
    let before = tmux(&running, &["list-sessions", "-F", "#{session_name}"]);
    let submitted = running.fixture.join("send-was-submitted");
    let reference = format!("touch {}", submitted.display());
    cx.update(|_, cx| {
        host.ask(
            Ask::Send {
                reference: reference.clone(),
                target: None,
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "the Send drawer", |cx| {
        cx.debug_bounds("send-to").is_some()
    });
    add_to_send(cx, "send-target-first".into());
    until(cx, "send launcher", |cx| {
        cx.debug_bounds("send-body").is_some()
    });
    scroll_to_launch(cx, "send-above");
    // Send's launcher comes after one per window.
    let send_launch: &'static str = Box::leak(format!("launch-{MAX_WINDOWS}").into_boxed_str());
    until(cx, "visible send launch button", |cx| {
        cx.debug_bounds(send_launch)
            .zip(cx.debug_bounds("send-above"))
            .is_some_and(|(button, viewport)| viewport.contains(&button.center()))
    });
    click(cx, send_launch.into());
    let mut new_name = String::new();
    until(cx, "send session", |_cx| {
        let now = tmux(&running, &["list-sessions", "-F", "#{session_name}"]);
        if let Some(name) = now
            .lines()
            .find(|name| !before.lines().any(|old| old == *name))
        {
            new_name = name.to_string();
            true
        } else {
            false
        }
    });
    sized_to(cx, &running, &new_name, grid);
    until(cx, "new agent paste completed", |cx| {
        cx.debug_bounds("send-body").is_none()
    });
    // The new session runs the login shell, whose prompt and the reference
    // can be wider than the tile's grid: read the wrapped line joined.
    until(cx, "reference pasted into the new agent", |_cx| {
        tmux(&running, &["capture-pane", "-p", "-J", "-t", &new_name]).contains(&reference)
    });
    assert!(
        !submitted.exists(),
        "new agent must not submit the pasted command"
    );
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn launcher_browses_and_selects_node_flags(cx: &mut TestAppContext) {
    let Some(running) = start_with_harness("terminals-flags", true) else {
        return;
    };
    let settings = ahjo_testkit::fresh_dir("flags-ui-settings").join("app.json");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let path = settings.clone();
    let (_shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[terminals], Some(url), Some(path), window, cx)
    });
    until(cx, "fake harness", |cx| {
        cx.debug_bounds("harness-0-fake").is_some()
    });
    click(cx, "harness-0-fake".into());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "fake harness selected", |cx| {
        page.read_with(cx, |p, cx| {
            p.launchers[0].read(cx).harness.as_deref() == Some("fake")
        })
    });
    until(cx, "visible Browse control", |cx| {
        cx.debug_bounds("flags-browse-0")
            .zip(cx.debug_bounds("launcher-scroll-0"))
            .is_some_and(|(button, viewport)| viewport.contains(&button.center()))
    });
    click(cx, "flags-browse-0".into());
    cx.run_until_parked();
    scroll_to_launch(cx, "launcher-scroll-0");
    until(cx, "verbose flag", |cx| {
        cx.debug_bounds("flag-0---verbose").is_some()
    });
    click(cx, "flag-0---verbose".into());
    until(cx, "flag in preview", |cx| {
        cx.debug_bounds("flag-line-0---verbose").is_some()
    });
    scroll_to_launch(cx, "launcher-scroll-0");
    until(cx, "visible launch button", |cx| {
        cx.debug_bounds("launch-0")
            .zip(cx.debug_bounds("launcher-scroll-0"))
            .is_some_and(|(button, viewport)| viewport.contains(&button.center()))
    });
    click(cx, "launch-0".into());
    until(cx, "selected flag reaches the harness", |_| {
        std::fs::read_to_string(running.fixture.join("runs"))
            .is_ok_and(|runs| runs.contains("--verbose"))
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn restart_recovers_the_launched_harness_and_folder(cx: &mut TestAppContext) {
    let Some(running) = start_with_restart_harness("terminals-restart-harness", true, true) else {
        return;
    };
    let settings = ahjo_testkit::fresh_dir("restart-harness-settings").join("app.json");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let path = settings.clone();
    let (_shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[terminals], Some(url), Some(path), window, cx)
    });
    until(cx, "fake harness", |cx| {
        cx.debug_bounds("harness-0-fake").is_some()
    });
    click(cx, "harness-0-fake".into());
    scroll_to_launch(cx, "launcher-scroll-0");
    until(cx, "launch button", |cx| {
        cx.debug_bounds("launch-0").is_some()
    });
    click(cx, "launch-0".into());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "session bound", |cx| {
        page.read_with(cx, |p, _| p.settings.workspace.shown(0).is_some())
    });
    let name = page.read_with(cx, |p, _| {
        p.settings.workspace.shown(0).unwrap().key.name.clone()
    });
    // The node starts its shell through a launch gate and types the harness
    // into it: tmux's start command therefore identifies the gate, while the
    // fake's run records below prove which harness and flags actually ran.
    assert!(
        tmux(
            &running,
            &[
                "display-message",
                "-p",
                "-t",
                &name,
                "#{pane_start_command}"
            ]
        )
        .contains("wait-for")
    );
    let runs = running.fixture.join("runs");
    until(cx, "fake harness started", |_| {
        std::fs::read_to_string(&runs).is_ok_and(|s| s.lines().count() == 1)
    });
    assert_eq!(
        tmux(
            &running,
            &["display-message", "-p", "-t", &name, "#{pane_current_path}"]
        ),
        running.fixture.display().to_string()
    );
    tmux(&running, &["kill-session", "-t", &name]);
    until(cx, "ended tile", |cx| {
        cx.debug_bounds("ended-0-0").is_some()
    });
    click(cx, "ended-0-0".into());
    until(cx, "fake harness restarted", |_| {
        std::fs::read_to_string(&runs).is_ok_and(|s| s.lines().count() == 2)
    });
    assert_eq!(
        tmux(
            &running,
            &["display-message", "-p", "-t", &name, "#{pane_current_path}"]
        ),
        running.fixture.display().to_string()
    );
    assert!(
        tmux(
            &running,
            &[
                "display-message",
                "-p",
                "-t",
                &name,
                "#{pane_start_command}"
            ]
        )
        .contains("wait-for")
    );
    let records = std::fs::read_to_string(runs).unwrap();
    assert!(
        records
            .lines()
            .all(|line| line == format!("{}|--marker", running.fixture.display()))
    );
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Ctrl+Shift+T opens a shell with no form in the focused session's
/// folder, named shell and then shell-2, each in a window beside the
/// focused one (desk AH105).
#[gpui::test]
fn ctrl_shift_t_opens_a_shell_beside_in_the_focused_folder(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-quick-shell") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "quick-shell", cx);
    let folder = settings.parent().unwrap().to_path_buf();
    tmux(
        &running,
        &[
            "send-keys",
            "-t",
            "alpha",
            &format!("cd '{}'", folder.display()),
            "Enter",
        ],
    );
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let want = folder.display().to_string();
    until(cx, "alpha in the folder", |cx| {
        page.read_with(cx, |p, _| {
            p.fleet
                .all
                .iter()
                .any(|s| s.name == "alpha" && s.cwd.as_deref() == Some(want.as_str()))
        })
    });
    let windows = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| {
            let ws = &p.settings.workspace;
            ws.windows()
                .iter()
                .map(|w| w.shown().map(|b| b.key.name.clone()))
                .collect::<Vec<_>>()
        })
    };
    let path = |name: &str| {
        tmux(
            &running,
            &["display-message", "-p", "-t", name, "#{pane_current_path}"],
        )
    };
    cx.simulate_keystrokes("ctrl-shift-t");
    until(cx, "shell beside alpha", |cx| {
        windows(cx).contains(&Some("shell".to_string()))
    });
    assert!(
        windows(cx).contains(&Some("alpha".to_string())),
        "alpha keeps its window"
    );
    until(cx, "shell in alpha's folder", |_| path("shell") == want);
    cx.simulate_keystrokes("ctrl-shift-t");
    until(cx, "a second shell", |cx| {
        windows(cx).contains(&Some("shell-2".to_string()))
    });
    assert_eq!(windows(cx).iter().flatten().count(), 3, "{:?}", windows(cx));
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A session the user kills in Swarm leaves its window with it; one that
/// ends on its own stays there as Ended
/// (`restart_of_external_session_uses_last_folder_and_says_shell`).
#[gpui::test]
fn a_session_the_user_kills_leaves_its_window(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-kill-leaves") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "kill-leaves", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let in_window = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| {
            (p.settings.workspace.tabs.iter())
                .flat_map(|t| &t.windows)
                .flat_map(|w| &w.sessions)
                .any(|b| b.key.name == "alpha")
        })
    };
    assert!(in_window(cx), "alpha is in a window");
    let row = cx
        .debug_bounds(Box::leak(
            format!("row-{}::alpha", running.node).into_boxed_str(),
        ))
        .expect("alpha's row");
    cx.simulate_mouse_down(row.center(), gpui::MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(row.center(), gpui::MouseButton::Right, Modifiers::none());
    until(cx, "alpha's menu", |cx| {
        cx.debug_bounds("menu-label-Kill session").is_some()
    });
    // A danger row arms on the first click and runs on the second.
    click(cx, "menu-label-Kill session".into());
    cx.run_until_parked();
    click(cx, "menu-label-Kill session".into());
    until(cx, "alpha killed", |_| {
        !tmux(&running, &["list-sessions", "-F", "#{session_name}"])
            .lines()
            .any(|name| name == "alpha")
    });
    until(cx, "alpha out of its window", |cx| !in_window(cx));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("ended-0-0").is_none(),
        "no Ended tile is left behind"
    );
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn restart_of_external_session_uses_last_folder_and_says_shell(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-restart-external") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "restart-external", cx);
    let folder = settings.parent().unwrap().to_path_buf();
    tmux(
        &running,
        &[
            "send-keys",
            "-t",
            "alpha",
            &format!("cd '{}'", folder.display()),
            "Enter",
        ],
    );
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let key = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "alpha".into(),
    };
    until(cx, "last folder observed", |cx| {
        page.read_with(cx, |p, _| {
            p.settings
                .restarts
                .get(&key.text())
                .is_some_and(|r| r.folder == folder.to_string_lossy())
        })
    });
    tmux(&running, &["kill-session", "-t", "alpha"]);
    until(cx, "ended tile", |cx| {
        cx.debug_bounds("ended-0-0").is_some()
    });
    let note = format!(
        "ended-note-0-alpha has ended. Restart opens a shell in {}.",
        folder.display()
    );
    let selector: &'static str = Box::leak(note.into_boxed_str());
    assert!(cx.debug_bounds(selector).is_some());
    // Its last screen stays.
    until_drawn(cx, &shell, DrawnAt::Page, &["alpha"]);
    click(cx, "ended-0-0".into());
    until(cx, "alpha restarted", |_| {
        tmux(&running, &["list-sessions", "-F", "#{session_name}"])
            .lines()
            .any(|name| name == "alpha")
    });
    // tmux lists the session as soon as it forks the pane's child, which
    // has the server's folder until it changes to the restart's and execs.
    let want = folder.display().to_string();
    until(cx, &format!("alpha's shell in {want}"), |_| {
        tmux(
            &running,
            &[
                "display-message",
                "-p",
                "-t",
                "alpha",
                "#{pane_current_path}",
            ],
        ) == want
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn send_chooses_a_pane_and_defaults_to_the_focused_pane(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-panes") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "send-panes", cx);
    tmux(
        &running,
        &["split-window", "-d", "-t", "alpha:0", "env PS1='$ ' sh"],
    );
    let ids = tmux(
        &running,
        &["list-panes", "-t", "alpha:0", "-F", "#{pane_id}"],
    );
    let panes: Vec<String> = ids.lines().map(str::to_owned).collect();
    assert_eq!(panes.len(), 2);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let key = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "alpha".into(),
    };
    until(cx, "two panes listed", |cx| {
        page.read_with(cx, |p, _| {
            p.fleet.session(&key).is_some_and(|s| s.panes.len() == 2)
        })
    });
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    let target = SessionTarget {
        node: NodeId(running.node.clone()),
        user: String::new(),
        name: "alpha".into(),
    };
    cx.update(|_, cx| {
        host.ask(
            Ask::Send {
                reference: "echo pane-second-$((40+2))".into(),
                target: Some(target.clone()),
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "pane chooser", |cx| {
        cx.debug_bounds("send-pane-1").is_some()
    });
    assert!(cx.debug_bounds("send-pane-selected-0").is_some());
    click(cx, "send-pane-1".into());
    until(cx, "second pane selected", |cx| {
        cx.debug_bounds("send-pane-selected-1").is_some()
    });
    click(cx, "send-go".into());
    until(cx, "text in second pane", |_| {
        tmux(&running, &["capture-pane", "-p", "-t", &panes[1]]).contains("pane-second-42")
    });
    assert!(!tmux(&running, &["capture-pane", "-p", "-t", &panes[0]]).contains("pane-second-42"));
    until(cx, "drawer closed", |cx| {
        cx.debug_bounds("send-go").is_none()
    });
    let second = panes[1].trim_start_matches('%').parse::<u32>().unwrap();
    cx.update(|_, cx| {
        page.update(cx, |p, cx| {
            p.settings.workspace.choose_pane(0, second);
            cx.notify();
        })
    });
    cx.update(|_, cx| {
        host.ask(
            Ask::Send {
                reference: "echo next".into(),
                target: Some(target.clone()),
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "focused pane selected by default", |cx| {
        cx.debug_bounds("send-pane-selected-1").is_some()
    });
    // The target can also be shown in a different tile; its displayed pane
    // remains the default even when another tile has focus.
    cx.update(|_, cx| {
        page.update(cx, |p, cx| {
            p.settings.workspace.set_windows(0, 2);
            p.settings
                .workspace
                .bind_in(0, 1, key.clone(), Some(second));
            p.settings.workspace.focus = 0;
            cx.notify();
        })
    });
    cx.update(|_, cx| {
        host.ask(
            Ask::Send {
                reference: "echo next".into(),
                target: Some(target),
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "other tile's pane selected", |cx| {
        cx.debug_bounds("send-pane-selected-1").is_some()
    });
    // Explicitly select that pane, then let it disappear: the drawer must
    // report the loss instead of silently sending into the other pane.
    click(cx, "send-pane-selected-1".into());
    tmux(&running, &["kill-pane", "-t", &panes[1]]);
    // The other pane was offered all along: the chosen one going from the
    // choices is what says the page has heard of the loss.
    until(cx, "only the remaining pane offered", |cx| {
        cx.debug_bounds("send-pane-0").is_some()
            && cx.debug_bounds("send-pane-selected-1").is_none()
    });
    click(cx, "send-go".into());
    until(cx, "pane loss reported", |cx| {
        page.read_with(cx, |p, _| {
            p.send
                .missed
                .iter()
                .any(|m| m.why.contains("selected pane") && m.why.contains("gone"))
        })
    });
    assert!(!tmux(&running, &["capture-pane", "-p", "-t", &panes[0]]).contains("echo next"));
    click(cx, "send-pane-0".into());
    let first = panes[0].trim_start_matches('%').parse::<u32>().unwrap();
    until(cx, "remaining pane selected", |cx| {
        page.read_with(cx, |p, _| p.send.pane == Some(first))
    });
    cx.update(|_, cx| {
        host.ask(
            Ask::Send {
                reference: "echo single".into(),
                target: Some(SessionTarget {
                    node: NodeId(running.node.clone()),
                    user: String::new(),
                    name: "beta".into(),
                }),
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "single-pane target", |cx| {
        page.read_with(cx, |p, _| {
            p.send.targets.iter().map(|k| k.name.as_str()).eq(["beta"])
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("send-pane-0").is_none());
    assert!(cx.debug_bounds("send-pane-selected-0").is_none());
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn cli_send_accepts_an_explicit_pane_id() {
    let Some(server) = Server::start_in("terminals-cli-send-pane") else {
        return;
    };
    server.new_session("cli-alpha", 100, 30);
    server.run(&["split-window", "-d", "-t", "cli-alpha:0", "env PS1='$ ' sh"]);
    let ids = server.run(&["list-panes", "-t", "cli-alpha:0", "-F", "#{pane_id}"]);
    let panes: Vec<&str> = ids.lines().collect();
    assert_eq!(panes, ["%0", "%1"]);
    let config = format!("[terminals]\nsocket = {:?}\n", server.socket_path());
    let node = Node::start(AREAS, &config).await.unwrap();
    ahjo_testkit::tmux::eventually("both panes listed", || {
        node.sessions()
            .list()
            .iter()
            .find(|s| s.name == "cli-alpha" && s.panes.len() == 2)
            .map(|_| ())
    })
    .await;
    let url = node.url();
    let args = [
        "send",
        "cli-alpha",
        "--pane",
        "1",
        "--text",
        "echo cli-pane-42",
        "--node",
        &url,
    ]
    .map(str::to_owned);
    assert_eq!(
        ahjo_node_kit::cli::run("session", &args, &mut Vec::new())
            .await
            .unwrap(),
        0
    );
    ahjo_testkit::tmux::eventually("CLI text in pane 1", || {
        server
            .run(&["capture-pane", "-p", "-t", "%1"])
            .contains("cli-pane-42")
            .then_some(())
    })
    .await;
    assert!(
        !server
            .run(&["capture-pane", "-p", "-t", "%0"])
            .contains("cli-pane-42")
    );
    node.stop().await;
}

#[gpui::test]
fn reveal_session_shows_the_requested_session_and_pane(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-reveal") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "reveal", cx);
    tmux(
        &running,
        &["split-window", "-d", "-t", "beta:0", "env PS1='$ ' sh"],
    );
    let ids = tmux(
        &running,
        &["list-panes", "-t", "beta:0", "-F", "#{pane_id}"],
    );
    let panes: Vec<u32> = ids
        .lines()
        .map(|s| s.trim_start_matches('%').parse().unwrap())
        .collect();
    assert_eq!(panes.len(), 2);
    assert_eq!(panes[0], 1, "the test's first beta pane is %1");
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let beta = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "beta".into(),
    };
    until(cx, "beta's two panes", |cx| {
        page.read_with(cx, |p, _| {
            p.fleet.session(&beta).is_some_and(|s| s.panes.len() == 2)
        })
    });
    let beta_id = page.read_with(cx, |p, _| p.fleet.session(&beta).unwrap().id.clone());
    click(cx, "tab-toy".into());
    until(cx, "toy page", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("toy")
    });
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    cx.update(|_, cx| {
        host.ask(
            Ask::Reveal {
                what: "session".into(),
                beside: true,
                id: "beta".into(),
                node: None,
                part: None,
            },
            cx,
        )
    })
    .unwrap();
    // From another page a session opens in Peek there, and the page stays
    // (desk AH138); the windows are left as they were.
    let windows = page.read_with(cx, |p, _| p.settings.workspace.clone());
    until(cx, "beta peeked without a pane", |cx| {
        page.read_with(cx, |p, _| p.peek.as_ref().is_some_and(|k| k.key == beta))
    });
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy"));
    assert_eq!(
        page.read_with(cx, |p, _| p.settings.workspace.clone()),
        windows
    );
    cx.update(|_, cx| {
        host.ask(
            Ask::Reveal {
                what: "session".into(),
                beside: true,
                id: "beta".into(),
                node: None,
                part: Some("1".into()),
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "beta's pane 1 in Peek", |cx| {
        page.read_with(cx, |p, _| {
            p.peek
                .as_ref()
                .is_some_and(|k| k.key == beta && k.pane == Some(1))
        })
    });
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy"));
    until(cx, "beta pane painted in Peek", |cx| {
        cx.debug_bounds("peek-body").is_some()
    });
    assert!(cx.update(|window, cx| page.read(cx).peek_focus.is_focused(window)));
    cx.simulate_input("echo revealed-pane-$((40+2))");
    cx.simulate_keystrokes("enter");
    until(cx, "typing reaches pane 1", |_| {
        tmux(&running, &["capture-pane", "-p", "-t", "%1"]).contains("revealed-pane-42")
    });
    assert!(
        !tmux(
            &running,
            &["capture-pane", "-p", "-t", &format!("%{}", panes[1])]
        )
        .contains("revealed-pane-42")
    );

    // On the Sessions page a reveal goes to the session's window: a bound
    // session in a hidden tile is restored there, not moved into the
    // focused tile; an id and a %pane work as well as a name and number.
    cx.simulate_keystrokes("shift-escape");
    click(cx, "tab-sessions-0".into());
    until(cx, "the Sessions page", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("sessions")
    });
    cx.update(|_, cx| {
        page.update(cx, |p, cx| {
            p.settings.workspace.bind_in(0, 1, beta.clone(), Some(1));
            p.settings.workspace.set_windows(0, 1);
            p.settings.workspace.focus = 0;
            cx.notify();
        })
    });
    cx.update(|_, cx| {
        host.ask(
            Ask::Reveal {
                what: "session".into(),
                beside: false,
                id: beta_id,
                node: Some(NodeId(running.node.clone())),
                part: Some(format!("%{}", panes[1])),
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "hidden bound tile restored", |cx| {
        page.read_with(cx, |p, _| {
            p.settings.workspace.focus == 1
                && p.settings
                    .workspace
                    .shown(1)
                    .is_some_and(|b| b.key == beta && b.pane == Some(panes[1]))
        })
    });
    // Asked beside the Sessions page (from a panel there), the session's
    // window comes forward too, not Peek.
    cx.update(|_, cx| {
        host.ask(
            Ask::Reveal {
                what: "session".into(),
                beside: true,
                id: "alpha".into(),
                node: None,
                part: None,
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "alpha's window forward", |cx| {
        page.read_with(cx, |p, _| {
            let ws = &p.settings.workspace;
            ws.shown(ws.focus).is_some_and(|b| b.key.name == "alpha")
        })
    });
    assert!(page.read_with(cx, |p, _| p.peek.is_none()), "no Peek here");
    let before = page.read_with(cx, |p, _| p.settings.workspace.clone());
    cx.update(|_, cx| {
        host.ask(
            Ask::Reveal {
                what: "session".into(),
                beside: false,
                id: "missing".into(),
                node: Some(NodeId(running.node.clone())),
                part: None,
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "missing session reported", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub()
                .read(cx)
                .frame
                .read(cx)
                .status
                .as_ref()
                .is_some_and(|status| {
                    status.failure
                        && status.text == format!("no session missing on {}", running.node)
                })
        })
    });
    assert_eq!(
        page.read_with(cx, |p, _| p.settings.workspace.clone()),
        before
    );
    cx.update(|_, cx| {
        host.ask(
            Ask::Reveal {
                what: "session".into(),
                beside: false,
                id: "beta".into(),
                node: Some(NodeId(running.node.clone())),
                part: Some("99999".into()),
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "missing pane reported", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub()
                .read(cx)
                .frame
                .read(cx)
                .status
                .as_ref()
                .is_some_and(|status| status.failure && status.text.contains("no pane 99999"))
        })
    });
    assert_eq!(
        page.read_with(cx, |p, _| p.settings.workspace.clone()),
        before
    );
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn work_item_in_terminal_opens_beside_and_focus_is_published(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-work-link") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "issue-link", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let toy = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    let sessions = cx.update(|_, cx| toy.model::<SessionList>(cx)).unwrap();
    until(cx, "alpha focused in the shared model", |cx| {
        sessions.read_with(cx, |list, _| {
            list.focused
                .as_ref()
                .is_some_and(|f| f.node == running.node && f.user.is_empty() && f.name == "alpha")
        })
    });
    tmux(
        &running,
        &[
            "send-keys",
            "-t",
            "alpha",
            "printf '\\033[2J\\033[Hparvi-pnu.7.3\\n'",
            "Enter",
        ],
    );
    until(cx, "work id printed", |cx| {
        page.read_with(cx, |p, _| {
            p.window_text(0)
                .is_some_and(|t| t.lines().any(|l| l.trim() == "parvi-pnu.7.3"))
        })
    });
    let pos = page.read_with(cx, |p, _| {
        let text = p.window_text(0).unwrap();
        let row = text
            .lines()
            .position(|line| line.trim() == "parvi-pnu.7.3")
            .unwrap();
        let geo = p.geo.borrow()[0];
        let origin = geo.origin.unwrap();
        let cell = geo.cell.unwrap();
        gpui::point(
            origin.x + cell.width * 3. + px(2.),
            origin.y + cell.height * row as f32 + px(2.),
        )
    });
    ITEM_ASK.with(|slot| *slot.borrow_mut() = None);
    cx.simulate_click(pos, Modifiers::none());
    until(cx, "work item asked", |_| {
        ITEM_ASK.with(|slot| slot.borrow().is_some())
    });
    let ask = ITEM_ASK.with(|slot| slot.borrow().clone()).unwrap();
    assert_eq!(
        ask,
        Ask::Reveal {
            what: "item".into(),
            id: "parvi-pnu.7.3".into(),
            node: Some(NodeId(running.node.clone())),
            part: None,
            beside: true
        }
    );
    until(cx, "item beside terminals", |cx| {
        cx.debug_bounds("toy-note").is_some()
    });
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("sessions"));
    let beta = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "beta".into(),
    };
    cx.update(|window, cx| {
        page.update(cx, |p, cx| {
            p.settings.workspace.set_windows(0, 2);
            p.attach(beta, 1, window, cx);
        })
    });
    until(cx, "beta focused in shared model", |cx| {
        sessions.read_with(cx, |list, _| {
            list.focused
                .as_ref()
                .is_some_and(|f| f.node == running.node && f.user.is_empty() && f.name == "beta")
        })
    });
    until(cx, "alpha tile painted", |cx| {
        page.read_with(cx, |p, _| p.geo.borrow()[0].body.is_some())
    });
    let alpha = page.read_with(cx, |p, _| p.geo.borrow()[0].body.unwrap().center());
    cx.simulate_click(alpha, Modifiers::none());
    until(cx, "click focuses alpha in shared model", |cx| {
        sessions.read_with(cx, |list, _| {
            list.focused
                .as_ref()
                .is_some_and(|f| f.node == running.node && f.user.is_empty() && f.name == "alpha")
        })
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// From here on a new session's shell waits until the test runs `tmux
/// wait-for -S launch-status-release`, its launch unanswered. The file
/// returned is written once it waits.
fn gate_new_shells(running: &Running) -> std::path::PathBuf {
    let gate_shell = running.fixture.join("gate-shell");
    let gate_ready = running.fixture.join("gate-ready");
    let plain_shell = tmux(running, &["show-options", "-gv", "default-shell"]);
    let tmux_program = std::env::var_os("AHJO_TMUX").unwrap_or_else(|| "tmux".into());
    // Preserve tmux's -c invocation of the node's launch gate. Starting
    // bash before the engine attaches can lose its initial
    // bracketed-paste signal, which a capture of the screen cannot recover.
    ahjo_testkit::tmux::write_script(
        &gate_shell,
        format!(
            "#!/bin/sh\nif [ \"$1\" = -c ]; then exec '{plain_shell}' \"$@\"; fi\nprintf '%s\\n' \"$1\" > '{}'\n'{}' -S '{}' wait-for launch-status-release || exit\nexec '{plain_shell}' \"$@\"\n",
            gate_ready.display(),
            std::path::PathBuf::from(tmux_program).display(),
            running.socket.display()
        ),
    );
    tmux(
        running,
        &[
            "set-option",
            "-g",
            "default-shell",
            gate_shell.to_str().unwrap(),
        ],
    );
    gate_ready
}

/// Keep the first launch's shell from becoming ready until after a later
/// unknown-node ask has reported its failure. The node has already listed
/// the new session, but has not answered the launch yet.
#[gpui::test]
fn late_launch_success_does_not_replace_a_newer_failure(cx: &mut TestAppContext) {
    let Some(running) = start_with_harness("terminals-launch-status-order", true) else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "launch-status-order", cx);
    let gate_ready = gate_new_shells(&running);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.update(|_, cx| {
        page.update(cx, |p, cx| {
            p.settings.last_harness = Some("fake".into());
            cx.notify();
        })
    });
    let toy = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    let folder = folder_named(&settings, "alpha");
    cx.update(|_, cx| {
        toy.ask(
            Ask::Launch {
                node: NodeId(running.node.clone()),
                folder,
                issue: None,
            },
            cx,
        )
    })
    .unwrap();
    until(
        cx,
        "first launch listed and waiting to start its shell",
        |cx| {
            std::fs::read_to_string(&gate_ready).is_ok_and(|args| args == "-l\n")
                && page.read_with(cx, |p, _| {
                    !p.launches.is_empty()
                        && p.fleet
                            .all
                            .iter()
                            .any(|s| s.node == running.node && s.name == "alpha-2")
                })
        },
    );
    cx.update(|_, cx| {
        toy.ask(
            Ask::Launch {
                node: NodeId("nowhere".into()),
                folder: "/".into(),
                issue: None,
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "newer failure reported", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub()
                .read(cx)
                .frame
                .read(cx)
                .status
                .as_ref()
                .is_some_and(|status| {
                    status.failure
                        && status.text
                            == "Could not start a session in /: its node is not in the fleet"
                })
        })
    });
    tmux(&running, &["wait-for", "-S", "launch-status-release"]);
    until(cx, "first launch answered", |cx| {
        page.read_with(cx, |p, _| p.launches.is_empty())
    });
    until(cx, "the first launch's harness ran", |_| {
        std::fs::read_to_string(running.fixture.join("runs"))
            .is_ok_and(|runs| runs.lines().count() == 1)
    });
    let status = shell.read_with(cx, |s, cx| s.hub().read(cx).frame.read(cx).status.clone());
    assert_eq!(
        status.map(|s| (s.text, s.failure)),
        Some((
            "Could not start a session in /: its node is not in the fleet".into(),
            true
        ))
    );
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Shortcuts off from the keys panel, as a person turns them off.
fn keys_off(shell: &Entity<Shell>, cx: &mut VisualTestContext) {
    cx.simulate_keystrokes("ctrl-shift-k");
    cx.run_until_parked();
    cx.simulate_input("shortcuts off");
    cx.simulate_keystrokes("enter");
    until(cx, "keys off", |cx| {
        shell.read_with(cx, |s, cx| !s.hub().read(cx).settings.keys)
    });
}

/// The shell routes chords and Escape while a real terminal is attached:
/// Ctrl+Shift and a chord's letter is the app's, every Alt key, AltGr and
/// a Ctrl+Shift letter no chord takes reach the program, and with
/// shortcuts off only Ctrl+Shift+K, the way back, is the app's.
#[gpui::test]
fn chords_and_escape_route_around_an_attached_terminal(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-keys-journey") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "keys-journey", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.simulate_keystrokes("ctrl-shift-enter");
    until(cx, "Ctrl+Shift+Enter opens Send", |cx| {
        cx.debug_bounds("send-body").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "Escape closes Send", |cx| {
        cx.debug_bounds("send-body").is_none()
    });
    assert!(!page.read_with(cx, |p, cx| p.is_open("send", cx)));
    // What the program reads: its first eleven bytes.
    let read = |cx: &mut VisualTestContext, name: &str| {
        let file = running.fixture.join(name);
        tmux(
            &running,
            &[
                "send-keys",
                "-t",
                "alpha",
                &format!(
                    "stty raw -echo; dd bs=1 count=11 of='{}' 2>/dev/null; stty sane",
                    file.display()
                ),
                "Enter",
            ],
        );
        until(cx, "terminal waiting for bytes", |_| {
            tmux(
                &running,
                &[
                    "display-message",
                    "-p",
                    "-t",
                    "alpha",
                    "#{pane_current_command}",
                ],
            )
            .trim()
                == "dd"
        });
        file
    };
    // A key as a platform reports it; `typed` where the platform says it
    // types a character, as Windows does for AltGr.
    let key = |cx: &mut VisualTestContext, key: &str, ch: &str, modifiers: Modifiers, typed| {
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: gpui::Keystroke {
                key: key.into(),
                key_char: Some(ch.into()),
                modifiers,
            },
            is_held: false,
            prefer_character_input: typed,
        });
        cx.run_until_parked();
    };
    let file = read(cx, "program-bytes");
    // Escape, the shell's Alt+B and Alt+F and Claude Code's Alt+P, a
    // Ctrl+Shift letter no chord takes (Ctrl+X to the program), and AltGr+2
    // on a Finnish keyboard on Windows (Ctrl+Alt), whose @ arrives as text.
    cx.simulate_keystrokes("escape alt-b alt-f alt-p ctrl-shift-x");
    let altgr = Modifiers {
        control: true,
        alt: true,
        ..Modifiers::none()
    };
    key(cx, "2", "@", altgr, true);
    cx.simulate_input("@..");
    until(cx, "every key reaches the program", |_| {
        std::fs::read(&file).is_ok_and(|b| b == b"\x1b\x1bb\x1bf\x1bp\x18@..")
    });
    assert_eq!(
        page.read_with(cx, |p, _| p.settings.workspace.windows().len()),
        1,
        "no key above was a chord"
    );
    // A Finnish keyboard types Ctrl+Shift and the Plus key as Ctrl+?, the
    // platform dropping Shift from the key while it is held: a window is
    // added. Ctrl and the Plus key alone zooms the terminal instead.
    let ctrl = Modifiers {
        control: true,
        ..Modifiers::none()
    };
    cx.update(|window, _| {
        window.set_modifiers(Modifiers {
            shift: true,
            ..ctrl
        })
    });
    key(cx, "?", "?", ctrl, false);
    cx.update(|window, _| window.set_modifiers(Modifiers::none()));
    until(cx, "Finnish Ctrl+Shift+Plus adds a window", |cx| {
        page.read_with(cx, |p, _| p.settings.workspace.windows().len() == 2)
    });
    key(cx, "+", "+", ctrl, false);
    assert_eq!(
        page.read_with(cx, |p, _| p.settings.workspace.windows().len()),
        2,
        "Ctrl and the Plus key is the zoom's"
    );
    keys_off(&shell, cx);
    cx.simulate_keystrokes("ctrl-shift-enter");
    cx.run_until_parked();
    assert!(cx.debug_bounds("send-body").is_none());
    // The way back answers with shortcuts off: the panel opens with
    // Shortcuts on first.
    cx.simulate_keystrokes("ctrl-shift-k");
    until(cx, "the keys panel", |cx| {
        cx.debug_bounds("keys-zoom").is_some()
    });
    cx.simulate_keystrokes("enter");
    until(cx, "keys on", |cx| {
        shell.read_with(cx, |s, cx| s.hub().read(cx).settings.keys)
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn peek_keyboard_dismisses_and_restores_focus_after_a_chord(cx: &mut TestAppContext) {
    let Some(running) = start("peek-keyboard-focus") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "peek-keyboard-focus", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    cx.simulate_keystrokes("ctrl-shift-p");
    cx.simulate_input("beta");
    cx.simulate_keystrokes("enter");
    until(cx, "keyboard opens Peek", |cx| {
        cx.debug_bounds("peek-send").is_some()
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("peek-send").is_some(),
        "Escape is the session's in Peek"
    );
    cx.simulate_keystrokes("shift-escape");
    until(cx, "Shift+Escape closes Peek", |cx| {
        cx.debug_bounds("peek-send").is_none()
    });
    cx.simulate_input("echo peek-escape-restored");
    cx.simulate_keystrokes("enter");
    until(cx, "typing returns to the terminal", |cx| {
        shown(cx).contains("peek-escape-restored")
    });

    // Its close control closes it as Shift+Escape does, and the keys go
    // back to the terminal.
    cx.simulate_keystrokes("ctrl-shift-p");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("beta");
    cx.simulate_keystrokes("enter");
    until(cx, "keyboard opens Peek for its close control", |cx| {
        cx.debug_bounds("peek-send").is_some()
    });
    // It stands in Peek's own head, on none of the page's words.
    let card = cx.debug_bounds("peek").expect("Peek");
    let close = cx.debug_bounds("peek-close").expect("its ×");
    assert_eq!(card.intersect(&close), close, "{close:?} in {card:?}");
    click(cx, "peek-close".into());
    until(cx, "its × closes Peek", |cx| {
        cx.debug_bounds("peek-send").is_none()
    });
    cx.simulate_input("echo peek-close-restored");
    cx.simulate_keystrokes("enter");
    until(cx, "typing returns to the terminal after the ×", |cx| {
        shown(cx).contains("peek-close-restored")
    });

    cx.simulate_keystrokes("ctrl-shift-p");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("beta");
    cx.simulate_keystrokes("enter");
    until(cx, "keyboard reopens Peek", |cx| {
        cx.debug_bounds("peek-send").is_some()
    });
    cx.simulate_keystrokes("ctrl-shift-enter");
    until(cx, "Ctrl+Shift+Enter opens Send over Peek", |cx| {
        cx.debug_bounds("send-drawer").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "Escape returns to Peek", |cx| {
        cx.debug_bounds("send-drawer").is_none() && cx.debug_bounds("peek-send").is_some()
    });
    cx.simulate_keystrokes("ctrl-shift-m");
    until(cx, "Ctrl+Shift+M opens Overview over Peek", |cx| {
        cx.debug_bounds("overview-grid").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "Overview returns focus to Peek", |cx| {
        cx.debug_bounds("overview-grid").is_none() && cx.debug_bounds("peek-send").is_some()
    });
    cx.simulate_keystrokes("shift-escape");
    until(cx, "Shift+Escape then closes Peek", |cx| {
        cx.debug_bounds("peek-send").is_none()
    });
    cx.simulate_input("echo peek-chord-restored");
    cx.simulate_keystrokes("enter");
    until(cx, "typing returns after nested layer", |cx| {
        shown(cx).contains("peek-chord-restored")
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn a_mouse_down_anywhere_outside_peek_closes_it(cx: &mut TestAppContext) {
    let Some(running) = start("peek-click-outside") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "peek-click-outside", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let (alpha, beta) = (
        format!("row-{}::alpha", running.node),
        format!("row-{}::beta", running.node),
    );
    let peeked = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| p.peek.as_ref().map(|p| p.key.name.clone()))
    };
    until(cx, "beta in the rail", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    click(cx, beta.clone());
    until(cx, "beta peeked", |cx| {
        cx.debug_bounds("peek-body").is_some()
    });

    until_drawn(cx, &shell, DrawnAt::Layer("peek"), &["beta"]);
    until_drawn(cx, &shell, DrawnAt::Page, &["alpha"]);

    // What is done inside stays inside: a click, a selection dragged out
    // of the card, a menu opened in its terminal and its item picked.
    let card = cx.debug_bounds("peek").expect("Peek");
    let body = cx.debug_bounds("peek-body").expect("Peek's terminal");
    click(cx, "peek-body".into());
    let from = body.center();
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::none());
    let out = gpui::point(card.left() - px(20.), from.y);
    cx.simulate_mouse_move(out, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(out, gpui::MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(peeked(cx).as_deref(), Some("beta"), "a drag out keeps Peek");
    cx.simulate_mouse_down(from, gpui::MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(from, gpui::MouseButton::Right, Modifiers::none());
    until(cx, "Peek's terminal menu", |cx| {
        cx.debug_bounds("menu-label-Scroll back").is_some()
    });
    click(cx, "menu-label-Scroll back".into());
    until(cx, "the menu to close", |cx| {
        cx.debug_bounds("menu-label-Scroll back").is_none()
    });
    assert_eq!(peeked(cx).as_deref(), Some("beta"), "its menu keeps Peek");

    // Another session in the rail switches Peek to it; the one peeked
    // closes it.
    click(cx, alpha.clone());
    until(cx, "alpha peeked", |cx| {
        peeked(cx).as_deref() == Some("alpha")
    });
    click(cx, alpha.clone());
    until(cx, "a click on the peeked row closes Peek", |cx| {
        peeked(cx).is_none() && cx.debug_bounds("peek").is_none()
    });
    until_drawn(cx, &shell, DrawnAt::Layer("peek"), &[]);

    // The app's top bar, outside the page, closes it too, and a right
    // click outside does.
    click(cx, beta.clone());
    until(cx, "beta peeked again", |cx| {
        cx.debug_bounds("peek").is_some()
    });
    click(cx, "app-mark".into());
    until(cx, "the top bar closes Peek", |cx| {
        cx.debug_bounds("peek").is_none()
    });
    click(cx, beta.clone());
    until(cx, "beta peeked again", |cx| {
        cx.debug_bounds("peek").is_some()
    });
    let mark = cx.debug_bounds("app-mark").expect("the mark").center();
    cx.simulate_mouse_down(mark, gpui::MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(mark, gpui::MouseButton::Right, Modifiers::none());
    until(cx, "a right click outside closes Peek", |cx| {
        cx.debug_bounds("peek").is_none()
    });

    // What the click lands on still does its thing: a page's tab shows it.
    click(cx, beta);
    until(cx, "beta peeked again", |cx| {
        cx.debug_bounds("peek").is_some()
    });
    click(cx, "tab-toy".into());
    until(cx, "the toy shown and Peek closed", |cx| {
        cx.debug_bounds("toy-send").is_some() && cx.debug_bounds("peek").is_none()
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn overview_keyboard_dismisses_selects_and_routes_chords(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-overview-keys") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "overview-keys", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "both sessions in the overview", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.len() == 2)
    });

    cx.simulate_keystrokes("ctrl-shift-m");
    until(cx, "overview open", |cx| {
        cx.debug_bounds("overview-grid").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "Escape closes overview", |cx| {
        cx.debug_bounds("overview-grid").is_none()
    });

    cx.simulate_keystrokes("ctrl-shift-m");
    until(cx, "overview reopened", |cx| {
        cx.debug_bounds("overview-grid").is_some()
    });
    cx.simulate_keystrokes("ctrl-shift-m");
    until(cx, "Ctrl+Shift+M closes overview", |cx| {
        cx.debug_bounds("overview-grid").is_none()
    });

    // Its close control closes it, and the keys go back to the window.
    cx.simulate_keystrokes("ctrl-shift-m");
    until(cx, "overview reopened for its close control", |cx| {
        cx.debug_bounds("overview-grid").is_some()
    });
    click(cx, "overview-close".into());
    until(cx, "its × closes overview", |cx| {
        cx.debug_bounds("overview-grid").is_none()
    });
    cx.simulate_input("echo overview-close-restored");
    cx.simulate_keystrokes("enter");
    until(cx, "typing reaches the window after the ×", |cx| {
        shown(cx).contains("overview-close-restored")
    });

    cx.simulate_keystrokes("ctrl-shift-m");
    until(cx, "overview reopened for selection", |cx| {
        cx.debug_bounds("overview-grid").is_some()
    });
    let (index, wanted) = page.read_with(cx, |p, _| {
        let index = p.fleet.all.iter().position(|s| s.name == "beta").unwrap();
        (index, Key::of(&p.fleet.all[index]))
    });
    cx.simulate_keystrokes("right");
    until(cx, "arrow selects second session", |cx| {
        page.read_with(cx, |p, _| p.overview_cursor == 1)
    });
    cx.simulate_keystrokes("left");
    until(cx, "left selects the first session", |cx| {
        page.read_with(cx, |p, _| p.overview_cursor == 0)
    });
    cx.simulate_keystrokes("down");
    until(cx, "down selects the next row", |cx| {
        page.read_with(cx, |p, _| p.overview_cursor == 1)
    });
    cx.simulate_keystrokes("up");
    until(cx, "up selects the previous row", |cx| {
        page.read_with(cx, |p, _| p.overview_cursor == 0)
    });
    if index == 1 {
        cx.simulate_keystrokes("right");
    }
    cx.simulate_keystrokes("enter");
    until(cx, "Enter opens selected session", |cx| {
        cx.debug_bounds("overview-grid").is_none()
            && page.read_with(cx, |p, _| p.settings.workspace.bound(&wanted).is_some())
    });
    until(cx, "selected session is ready", |cx| {
        page.read_with(cx, |p, _| {
            p.window_text(p.settings.workspace.focus)
                .is_some_and(|text| text.contains('$'))
        })
    });
    cx.simulate_input("echo overview-keyboard-restored");
    cx.simulate_keystrokes("enter");
    until(cx, "typing reaches selected session", |_| {
        tmux(&running, &["capture-pane", "-p", "-t", "beta"]).contains("overview-keyboard-restored")
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A clipboard image travels through Send to the target node before its path
/// and the originating reference are delivered to the session.
#[gpui::test]
fn pasted_attachment_reaches_the_node_and_session(cx: &mut TestAppContext) {
    let Some(running) = start_config("terminals-pasted-attachment", false, false, true, false)
    else {
        return;
    };
    let received = running.fixture.join("received");
    tmux(
        &running,
        &[
            "send-keys",
            "-t",
            "alpha",
            &format!("cat > '{}'", received.display()),
            "Enter",
        ],
    );
    let (shell, cx, settings) = open_with_alpha(&running, "pasted-attachment", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    cx.update(|_, cx| {
        host.ask(
            Ask::Send {
                reference: "file /example.txt".into(),
                target: None,
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "Send drawer", |cx| cx.debug_bounds("send-go").is_some());
    let bytes = vec![1, 2, 3, 4, 5];
    let image = gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes.clone());
    cx.write_to_clipboard(gpui::ClipboardItem::new_image(&image));
    cx.update(|window, cx| {
        page.update(cx, |p, cx| {
            ahjo_app_kit::widgets::field::focus(&p.send_message, window, cx);
        })
    });
    cx.simulate_keystrokes("ctrl-v");
    until(cx, "clipboard attachment", |cx| {
        page.read_with(cx, |p, _| !p.send.files.is_empty())
    });
    click(cx, "send-go".into());
    let mut path = std::path::PathBuf::new();
    until(cx, "reference and drop path delivered", |_| {
        let Ok(text) = std::fs::read_to_string(&received) else {
            return false;
        };
        if !text.contains("file /example.txt") {
            return false;
        }
        let Some(drop) = text.lines().find_map(|line| line.strip_prefix("- ")) else {
            return false;
        };
        path = drop.into();
        path.exists()
    });
    assert!(path.to_string_lossy().contains("drops"));
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Hooks mark both the session and its tab until a CLI acknowledgement.
#[gpui::test]
fn hook_reports_mark_session_and_tab_until_cli_seen(cx: &mut TestAppContext) {
    struct ToneLog;
    static TONES: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    static LOGGER: ToneLog = ToneLog;
    impl log::Log for ToneLog {
        fn enabled(&self, _: &log::Metadata<'_>) -> bool {
            true
        }
        fn log(&self, record: &log::Record<'_>) {
            if record.target() == "ahjo_terminals_app::sound" {
                TONES.lock().unwrap().push(record.args().to_string());
            }
        }
        fn flush(&self) {}
    }
    log::set_logger(&LOGGER).expect("install the tone observer");
    log::set_max_level(log::LevelFilter::Warn);
    let Some(running) = start("terminals-hook-journey") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "hook-journey", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.update(|_, cx| page.update(cx, |p, _| p.settings.event_tone = true));
    let key = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "alpha".into(),
    };
    let id = page.read_with(cx, |p, _| p.fleet.session(&key).unwrap().id.clone());
    // The terminal is not being looked at, so a report remains news.
    click(cx, "tab-toy".into());
    for (event, kind) in [
        ("finished", ahjo_terminals_contract::EventKind::Finished),
        (
            "needs-input",
            ahjo_terminals_contract::EventKind::NeedsInput,
        ),
    ] {
        let url = format!(
            "{}/api/agent/event?session=%24{}&event={event}",
            running.url,
            &id[1..]
        );
        ahjo_node_kit::hook::report(&[url, "{\"message\":\"ready\"}".into()]);
        until(cx, "hook marks the row and tab", |cx| {
            page.read_with(cx, |p, _| {
                p.fleet
                    .session(&key)
                    .and_then(|s| p.marked(s))
                    .is_some_and(|e| e.kind == kind)
                    && p.tab_marked(0)
            })
        });
        // Its row says "ready", on every page.
        until_drawn(cx, &shell, DrawnAt::LeftColumn, &["alpha"]);
        until(cx, "tone requested on the test platform", |_| {
            TONES
                .lock()
                .unwrap()
                .iter()
                .any(|line| line.contains(&format!("tone {event} not played")))
        });
        let args = ["mark-seen", "alpha", "--node", &running.url].map(str::to_owned);
        let runtime = tokio::runtime::Runtime::new().unwrap();
        assert_eq!(
            runtime
                .block_on(ahjo_node_kit::cli::run("session", &args, &mut Vec::new()))
                .unwrap(),
            0
        );
        until(cx, "seen clears the row and tab", |cx| {
            page.read_with(cx, |p, _| {
                p.fleet.session(&key).is_some_and(|s| p.marked(s).is_none()) && !p.tab_marked(0)
            })
        });
        until_drawn(cx, &shell, DrawnAt::LeftColumn, &[]);
    }
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Showing a session is looking at it, whether or not a window manager says
/// the app's window is active: the test window never is, like a bare display.
#[gpui::test]
fn clicking_a_marked_session_clears_its_mark(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-mark-click") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "mark-click", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let key = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "alpha".into(),
    };
    let id = page.read_with(cx, |p, _| p.fleet.session(&key).unwrap().id.clone());
    let url = format!(
        "{}/api/agent/event?session=%24{}&event=needs-input",
        running.url,
        &id[1..]
    );
    ahjo_node_kit::hook::report(&[url, "{\"message\":\"ready\"}".into()]);
    until(cx, "the report marks the row", |cx| {
        page.read_with(cx, |p, _| {
            p.fleet.session(&key).is_some_and(|s| p.marked(s).is_some())
        })
    });
    click(cx, format!("row-{}::alpha", running.node));
    until(cx, "showing the session clears its mark", |cx| {
        page.read_with(cx, |p, _| {
            p.fleet.session(&key).is_some_and(|s| p.marked(s).is_none())
        })
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A report is seen in Peek as in a window, over another page and with the
/// session in no window: looking at it there clears what it asked, and so
/// does a key pressed there after a later report.
#[gpui::test]
fn a_report_is_seen_in_peek_over_another_page(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-mark-peek") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "mark-peek", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let key = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "beta".into(),
    };
    let id = page.read_with(cx, |p, _| p.fleet.session(&key).unwrap().id.clone());
    let asks = || {
        let url = format!(
            "{}/api/agent/event?session=%24{}&event=needs-input",
            running.url,
            &id[1..]
        );
        ahjo_node_kit::hook::report(&[url, "{\"message\":\"May I?\"}".into()]);
    };
    // What the node says of the session, as every device and the CLI hear it.
    let news = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| {
            p.fleet
                .session(&key)
                .and_then(|s| s.event.as_ref())
                .map(|e| (e.at, e.seen))
        })
    };
    click(cx, "tab-toy".into());
    asks();
    until(cx, "beta asks", |cx| {
        news(cx).is_some_and(|(_, seen)| !seen)
    });
    click(cx, format!("row-{}::beta", running.node));
    until(cx, "beta in Peek", |cx| {
        cx.debug_bounds("peek-body").is_some()
    });
    until(cx, "looking in Peek is seen", |cx| {
        news(cx).is_some_and(|(_, seen)| seen)
    });
    let (first, _) = news(cx).unwrap();
    asks();
    until(cx, "beta asks again", |cx| {
        news(cx).is_some_and(|(at, _)| at > first)
    });
    cx.simulate_input("y");
    until(cx, "the answer in Peek is seen", |cx| {
        news(cx).is_some_and(|(at, seen)| at > first && seen)
    });
    assert!(
        page.read_with(cx, |p, _| p.settings.workspace.bound(&key).is_none()),
        "beta was never put in a window"
    );
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Ctrl+Shift+N with all eight windows of the tab holding a session opens the
/// launcher in a new tab and leaves those windows as they were.
#[gpui::test]
fn the_launcher_opens_a_new_tab_when_the_windows_are_full(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-launch-full") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "launch-full", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let full: Vec<Key> = (0..MAX_WINDOWS)
        .map(|i| Key {
            node: running.node.clone(),
            user: String::new(),
            name: format!("held-{i}"),
        })
        .collect();
    cx.update(|_, cx| {
        page.update(cx, |p, _| {
            let ws = &mut p.settings.workspace;
            ws.set_windows(0, MAX_WINDOWS);
            for (w, key) in full.iter().enumerate() {
                ws.bind_in(0, w, key.clone(), None);
            }
        })
    });
    cx.simulate_keystrokes("ctrl-shift-n");
    page.read_with(cx, |p, _| {
        let ws = &p.settings.workspace;
        assert_eq!((ws.count, ws.active), (2, 1), "a new tab is shown");
        assert!(ws.windows()[ws.focus].is_empty(), "its window is free");
        assert!(
            ws.tabs[0].windows.iter().all(|w| !w.is_empty()),
            "the full tab is kept"
        );
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Links emitted by a scratch tmux session reach the platform and the page
/// that answers paths, including a path wrapped by the terminal grid.
#[gpui::test]
fn terminal_links_open_url_and_wrapped_quoted_path(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-link-journey") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "link-journey", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let path = format!("/tmp/{}/leaf.txt", "long".repeat(55));
    let command =
        format!("printf '\\033[2J\\033[H\"{path}\"\\nhttps://example.test/safe\\n🙂X\\n'");
    tmux(&running, &["send-keys", "-t", "alpha", &command, "Enter"]);
    until(cx, "terminal links and emoji printed", |cx| {
        let text = shown(cx);
        text.lines()
            .any(|line| line.trim() == "https://example.test/safe")
            && text.lines().any(|line| line.trim() == "🙂 X")
    });
    let position = |cx: &mut VisualTestContext, needle: &str| {
        page.read_with(cx, |p, _| {
            let text = p.window_text(0).unwrap();
            let (row, line) = text
                .lines()
                .enumerate()
                .find(|(_, line)| line.contains(needle))
                .unwrap();
            let col = line.find(needle).unwrap();
            let geo = p.geo.borrow()[0];
            let origin = geo.origin.unwrap();
            let cell = geo.cell.unwrap();
            gpui::point(
                origin.x + cell.width * col as f32 + px(2.),
                origin.y + cell.height * row as f32 + px(2.),
            )
        })
    };
    let url = position(cx, "https://example.test/safe");
    cx.simulate_click(url, Modifiers::none());
    until(cx, "URL opened", |cx| {
        cx.opened_url().as_deref() == Some("https://example.test/safe")
    });
    ITEM_ASK.with(|slot| *slot.borrow_mut() = None);
    let path_pos = position(cx, "/tmp/");
    cx.simulate_click(path_pos, Modifiers::none());
    until(cx, "wrapped path opened", |_| {
        ITEM_ASK.with(|slot| matches!(&*slot.borrow(), Some(Ask::OpenPath { path: got, beside: true, .. }) if got == &path))
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A path broken over two rows opens the file that stands on the device:
/// with the break read as a space, or without one (ahjo-oynu).
#[gpui::test]
fn a_path_broken_at_a_space_opens_the_file_that_stands(cx: &mut TestAppContext) {
    let Some(running) = start_config("terminals-broken-path", false, false, true, false) else {
        return;
    };
    let spaced = running.fixture.join("Island sounds.html");
    let joined = running.fixture.join("Lakesounds.html");
    let (_shell, cx, settings) = open_with_alpha(&running, "broken-path", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let cols = page.read_with(cx, |p, _| {
        let at = p.slot_pane(0).unwrap();
        let session = p.fleet.session_of_pane(&at.node, at.pane).unwrap();
        let pane = session.panes.iter().find(|pane| pane.id == at.pane);
        usize::from(pane.unwrap().cols)
    });
    for (file, first) in [(&spaced, "Island"), (&joined, "Lake")] {
        std::fs::write(file, "<p>sounds</p>").unwrap();
        // The row ends where the file's second word no longer fits.
        let path = running.fixture.join(first).display().to_string();
        let lead = "x".repeat(cols - 4 - path.len());
        let command = format!("printf '\\033[2J\\033[H  {lead} {path}\\n  sounds.html\\n'");
        tmux(&running, &["send-keys", "-t", "alpha", &command, "Enter"]);
        let position = |cx: &mut VisualTestContext| {
            page.read_with(cx, |p, _| {
                let text = p.window_text(0)?;
                let rows: Vec<&str> = text.lines().collect();
                let row = rows.iter().position(|l| l.trim_end() == "  sounds.html")?;
                if !rows[row.checked_sub(1)?].trim_end().ends_with(&path) {
                    return None;
                }
                let geo = p.geo.borrow()[0];
                let (origin, cell) = (geo.origin?, geo.cell?);
                Some(gpui::point(
                    origin.x + cell.width * 4. + px(2.),
                    origin.y + cell.height * row as f32 + px(2.),
                ))
            })
        };
        until(cx, "the broken path printed", |cx| position(cx).is_some());
        ITEM_ASK.with(|slot| *slot.borrow_mut() = None);
        let at = position(cx).expect("printed");
        cx.simulate_click(at, Modifiers::none());
        let want = file.display().to_string();
        until(cx, "the file that stands opened", |_| {
            ITEM_ASK.with(|slot| matches!(&*slot.borrow(), Some(Ask::OpenPath { path: got, beside: true, .. }) if got == &want))
        });
    }
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn a_picture_named_in_a_session_shows_small_and_opens_beside(cx: &mut TestAppContext) {
    let Some(running) = start_config("terminals-pictures", false, false, true, false) else {
        return;
    };
    let picture = running.fixture.join("plan.svg");
    std::fs::write(
        &picture,
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="40" height="20"><rect width="40" height="20" fill="#c33"/></svg>"##,
    )
    .unwrap();
    let (_shell, cx, settings) = open_with_alpha(&running, "pictures", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let path = picture.display().to_string();
    let command = format!("printf '\\033[2J\\033[Hmade {path}\\n'");
    tmux(&running, &["send-keys", "-t", "alpha", &command, "Enter"]);
    until(cx, "the picture drawn small at its row", |cx| {
        page.read_with(cx, |p, _| !p.chips.borrow()[0].is_empty())
    });
    let chip = page.read_with(cx, |p, _| p.chips.borrow()[0][0].bounds);
    ITEM_ASK.with(|slot| *slot.borrow_mut() = None);
    cx.simulate_click(chip.center(), Modifiers::none());
    until(cx, "the picture opened beside", |_| {
        ITEM_ASK.with(|slot| matches!(&*slot.borrow(), Some(Ask::OpenPath { path: got, beside: true, .. }) if got == &path))
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn a_mermaid_diagram_a_session_prints_draws_small_and_opens_beside(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-diagram") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "diagram", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    // As Claude Code shows a mermaid block: no fences, the body indented.
    let command = "printf '\\033[2J\\033[Hflowchart LR\\n    A[Build] --> B[Test]\\n\\ndone\\n'";
    tmux(&running, &["send-keys", "-t", "alpha", command, "Enter"]);
    until(cx, "the diagram drawn small at its header", |cx| {
        page.read_with(cx, |p, _| !p.chips.borrow()[0].is_empty())
    });
    let chip = page.read_with(cx, |p, _| p.chips.borrow()[0][0].bounds);
    assert!(cx.debug_bounds("diagram-beside").is_none());
    cx.simulate_click(chip.center(), Modifiers::none());
    until(cx, "the diagram drawn beside", |cx| {
        cx.debug_bounds("diagram-beside").is_some()
    });
    // It opens in the window's panel, and Send hands it to a session as
    // its mermaid block.
    assert!(cx.debug_bounds("panel-right").is_some(), "in the panel");
    until_drawn(cx, &shell, DrawnAt::Panel("diagram"), &["alpha"]);
    click(cx, "diagram-send".into());
    until(cx, "Send with the diagram", |cx| {
        page.read_with(cx, |p, _| {
            p.send.reference.as_deref().is_some_and(|r| {
                r.starts_with("```mermaid\n") && r.contains("A[Build] --> B[Test]")
            })
        })
    });
    until_drawn(cx, &shell, DrawnAt::Panel("send"), &["alpha"]);
    // Send closed, the diagram it was opened from stands.
    click(cx, "panel-under-close".into());
    until(cx, "Send closed, the diagram back", |cx| {
        cx.debug_bounds("send-drawer").is_none() && cx.debug_bounds("diagram-beside").is_some()
    });
    // Its chip, clicked again, hides the panel.
    cx.simulate_click(chip.center(), Modifiers::none());
    until(cx, "the diagram hidden by its chip", |cx| {
        cx.debug_bounds("diagram-beside").is_none()
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn selection_copies_when_mouse_releases_outside_the_tile(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-selection-journey") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "selection-journey", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    tmux(
        &running,
        &[
            "send-keys",
            "-t",
            "alpha",
            "printf '\\033[2J\\033[Hcopy-marker\\n'",
            "Enter",
        ],
    );
    until(cx, "selection text", |cx| {
        shown(cx).lines().any(|line| line.trim() == "copy-marker")
    });
    let (start, end) = page.read_with(cx, |p, _| {
        let text = p.window_text(0).unwrap();
        let (row, line) = text
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains("copy-marker"))
            .unwrap();
        let col = line.find("copy-marker").unwrap();
        let geo = p.geo.borrow()[0];
        let origin = geo.origin.unwrap();
        let cell = geo.cell.unwrap();
        (
            gpui::point(
                origin.x + cell.width * col as f32 + px(2.),
                origin.y + cell.height * row as f32 + px(2.),
            ),
            gpui::point(
                origin.x + cell.width * (col + 11) as f32 + px(2.),
                origin.y + cell.height * row as f32 + px(2.),
            ),
        )
    });
    cx.simulate_mouse_down(start, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(end, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(
        gpui::point(px(0.), px(0.)),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    until(cx, "selection copied", |cx| {
        cx.read_from_clipboard()
            .and_then(|c| c.text())
            .is_some_and(|s| s.contains("copy-marker"))
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A line an agent broke over rows is copied as one; the same rows in a
/// shell are lines of their own. One the terminal wrapped is one in both.
#[gpui::test]
fn a_line_wrapped_over_rows_is_copied_as_one(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-copy-wrapped") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "copy-wrapped", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let cols = page.read_with(cx, |p, _| p.geo.borrow()[0].cols);
    // Words up to the edge, then the rest of the line on a row of its own.
    let words = "word ".repeat((cols - 8) / 5);
    let words = words.trim_end();
    let soft = "s".repeat(cols + 10);
    let script = running.fixture.join("rows.sh");
    // Named as the harness, a shell is one to tmux.
    let claude = running.fixture.join("claude");
    std::os::unix::fs::symlink("/bin/sh", &claude).unwrap();
    for (program, named, between) in [
        ("/bin/sh", "sh", "\n  "),
        (claude.to_str().unwrap(), "claude", " "),
    ] {
        std::fs::write(
            &script,
            format!("printf '\\033[2J\\033[H'\necho 'begin {named} {soft}'\necho '  {words}'\necho '  continuation end'\nread done\n"),
        )
        .unwrap();
        let run = format!("{program} {}", script.display());
        tmux(&running, &["send-keys", "-t", "alpha", &run, "Enter"]);
        until(cx, "the rows shown by the program", |cx| {
            let text = shown(cx);
            text.contains(&format!("begin {named} s"))
                && text.contains("continuation end")
                && page.read_with(cx, |p, _| {
                    let at = p.slot_pane(0).unwrap();
                    let session = p.fleet.session_of_pane(&at.node, at.pane);
                    session.is_some_and(|s| {
                        s.panes
                            .iter()
                            .any(|x| x.id == at.pane && x.command.as_deref() == Some(named))
                    })
                })
        });
        let (from, to) = page.read_with(cx, |p, _| {
            let geo = p.geo.borrow()[0];
            let (origin, cell) = (geo.origin.unwrap(), geo.cell.unwrap());
            let text = p.window_text(0).unwrap();
            let row = |what: &str| text.lines().position(|l| l.contains(what)).unwrap();
            let at = |row: usize, col: usize| {
                gpui::point(
                    origin.x + cell.width * col as f32 + px(2.),
                    origin.y + cell.height * row as f32 + px(2.),
                )
            };
            (at(row("begin"), 0), at(row("continuation end"), 18))
        });
        cx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::none());
        let want = format!("begin {named} {soft}\n  {words}{between}continuation end");
        until(cx, "the lines copied as they were", |cx| {
            cx.read_from_clipboard().and_then(|c| c.text()) == Some(want.clone())
        });
        tmux(&running, &["send-keys", "-t", "alpha", "Enter"]);
    }
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A tag dragged along its window's strip onto another takes its place, as
/// a browser's tab does, and the window does not split.
#[gpui::test]
fn a_tag_dragged_onto_another_in_its_strip_takes_its_place(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-tag-order") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "tag-order", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    page.update(cx, |p, cx| {
        let ws = &mut p.settings.workspace;
        let beta = Key {
            name: "beta".into(),
            ..ws.shown(0).unwrap().key.clone()
        };
        ws.bind(0, beta, None);
        cx.notify();
    });
    until(cx, "both tags", |cx| {
        cx.debug_bounds("tag-0-alpha").is_some() && cx.debug_bounds("tag-0-beta").is_some()
    });
    let names = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| {
            p.settings.workspace.windows()[0]
                .sessions
                .iter()
                .map(|b| b.key.name.clone())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(names(cx), ["alpha", "beta"]);
    let from = cx.debug_bounds("tag-0-beta").unwrap().center();
    let to = cx.debug_bounds("tag-0-alpha").unwrap().center();
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        gpui::point(from.x - px(10.), from.y),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::none());
    until(cx, "beta first", |cx| names(cx) == ["beta", "alpha"]);
    page.read_with(cx, |p, _| {
        let ws = &p.settings.workspace;
        assert_eq!(
            ws.windows().iter().filter(|w| !w.is_empty()).count(),
            1,
            "no split"
        );
        assert_eq!(
            ws.shown(0).unwrap().key.name,
            "beta",
            "the dragged tag shows"
        );
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Arrange a real session using the same page actions as the tab menus and
/// drag another session from the rail into an empty window.
#[gpui::test]
fn arrange_tabs_view_drag_and_sizing_on_a_live_node(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-arrange-journey") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "arrange-journey", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let run_item = |cx: &mut VisualTestContext, tab: usize, label: &str| {
        let action = page.read_with(cx, |p, _| {
            p.tab_menu(tab)
                .into_iter()
                .find(|r| r.label == label)
                .unwrap()
                .run
                .unwrap()
        });
        cx.update(|window, cx| action(window, cx));
    };
    let two = page.read_with(cx, |p, _| {
        p.tab_menu(0)
            .into_iter()
            .find(|r| r.label == "Windows")
            .unwrap()
            .sub
            .into_iter()
            .find(|r| r.label == "2")
            .unwrap()
            .run
            .unwrap()
    });
    cx.update(|window, cx| two(window, cx));
    // The new window is empty and not focused: it says what it is for.
    until(cx, "second window", |cx| {
        cx.debug_bounds("empty-window-1").is_some()
    });
    let beta: &'static str = Box::leak(format!("row-{}::beta", running.node).into_boxed_str());
    until(cx, "beta row", |cx| cx.debug_bounds(beta).is_some());
    let from = cx.debug_bounds(beta).unwrap().center();
    let to = cx.debug_bounds("empty-window-1").unwrap().center();
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        gpui::point(from.x + px(10.), from.y),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::none());
    until(cx, "beta bound by dragging", |cx| {
        page.read_with(cx, |p, _| {
            p.settings
                .workspace
                .shown(1)
                .is_some_and(|b| b.key.name == "beta")
        })
    });
    // Kept as view 1 from the tab menu, under a name typed over the one
    // its sessions gave it.
    let keep = page.read_with(cx, |p, _| {
        let menu = p.tab_menu(0);
        let views = &menu.iter().find(|r| r.label == "Views").unwrap().sub;
        let keep = &views
            .iter()
            .find(|r| r.label == "Keep this tab as view")
            .unwrap()
            .sub;
        keep[0].run.clone().unwrap()
    });
    cx.update(|window, cx| keep(window, cx));
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Morning");
    cx.simulate_keystrokes("enter");
    until(cx, "view kept", |cx| {
        page.read_with(cx, |p, _| {
            p.settings
                .workspace
                .view(1)
                .is_some_and(|v| v.name == "Morning" && v.tab.count == 2)
        })
    });
    until(cx, "tab add control", |cx| {
        cx.debug_bounds("tab-add").is_some()
    });
    click(cx, "tab-add".into());
    until(cx, "second tab", |cx| {
        cx.debug_bounds("tab-sessions-1").is_some()
    });
    run_item(cx, 1, "Rename tab");
    cx.simulate_input("Ops");
    cx.simulate_keystrokes("enter");
    until(cx, "tab renamed", |cx| {
        page.read_with(cx, |p, _| {
            p.settings.workspace.tabs[1].name.as_deref() == Some("Ops")
        })
    });
    run_item(cx, 1, "Close tab");
    until(cx, "tab removed", |cx| {
        page.read_with(cx, |p, _| p.settings.workspace.shown_tabs().len() == 1)
    });
    // Down to one window, then the view lays the two out again.
    let sub_act = |cx: &mut VisualTestContext, menu: &str, label: &str| {
        let action = page.read_with(cx, |p, _| {
            p.tab_menu(0)
                .into_iter()
                .find(|r| r.label == menu)
                .unwrap()
                .sub
                .into_iter()
                .find(|r| r.label == label)
                .unwrap()
                .run
                .unwrap()
        });
        cx.update(|window, cx| action(window, cx));
    };
    sub_act(cx, "Windows", "1");
    until(cx, "one window", |cx| {
        page.read_with(cx, |p, _| p.settings.workspace.windows().len() == 1)
    });
    sub_act(cx, "Views", "1  Morning");
    until(cx, "the view restores beta", |cx| {
        page.read_with(cx, |p, _| {
            let ws = &p.settings.workspace;
            ws.windows().len() == 2 && ws.shown(1).is_some_and(|b| b.key.name == "beta")
        })
    });
    until(cx, "every shown window sizes its session", |cx| {
        page.read_with(cx, |p, _| {
            p.fleet
                .all
                .iter()
                .filter(|s| s.name == "alpha" || s.name == "beta")
                .all(|s| s.seat == Some(ahjo_terminals_contract::SizingPane::Mine))
        })
    });
    // Renaming the view from the tab's menu: a popup beside where the menu
    // was asked for. Escape lets it go, its name kept, and the keyboard is
    // back in the terminal it was in, which a closed popup never takes.
    let term = page.read_with(cx, |p, _| p.term_focus.clone());
    cx.update(|window, cx| window.focus(&term, cx));
    let tab = cx.debug_bounds("tab-sessions-0").unwrap().center();
    cx.simulate_mouse_down(tab, gpui::MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(tab, gpui::MouseButton::Right, Modifiers::none());
    click(cx, "menu-label-Views".into());
    click(cx, "menu-label-Rename view".into());
    click(cx, "menu-label-1  Morning".into());
    until(cx, "view name popup", |cx| {
        cx.debug_bounds("view-name").is_some()
    });
    let popup = cx.debug_bounds("popup").unwrap();
    assert!(
        popup.top() >= tab.y
            && popup.top() - tab.y < px(24.)
            && (popup.left() - tab.x).abs() < px(24.),
        "{popup:?} beside the tab's menu at {tab:?}"
    );
    assert!(
        cx.update(|window, cx| page.read(cx).view_name.focus_handle(cx).is_focused(window)),
        "the popup has the keys"
    );
    cx.simulate_keystrokes("x escape");
    until(cx, "view name let go", |cx| {
        cx.debug_bounds("view-name").is_none()
    });
    assert_eq!(
        page.read_with(cx, |p, _| p
            .settings
            .workspace
            .view(1)
            .map(|v| v.name.clone())),
        Some("Morning".into()),
        "Escape keeps the name"
    );
    assert!(
        cx.update(|window, _| term.is_focused(window)),
        "the keys are the terminal's again"
    );
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// The offered recent folder is completed by Tab and used by the fake harness.
/// A click on a folder row, in a list scrolled by the wheel, goes into that
/// folder as Tab does, with the press and the release in frames of their
/// own as a person's click is (AH63, ahjo-1b8b.3). The press once took the
/// keyboard from the field, so the next frame shrank the list to the
/// recent folders and the release found no row, or another one. The field
/// keeps the keyboard, so typing and the arrows go on, and the pointer's
/// motion and the arrows move one lit row that Enter takes. The
/// wheel over the rows moves them alone, not the launcher's fields.
#[gpui::test]
fn a_folder_clicked_in_a_scrolled_list_is_gone_into_and_enter_launches_there(
    cx: &mut TestAppContext,
) {
    let Some(running) = start_with_restart_harness("terminals-folder-click", true, true) else {
        return;
    };
    for n in 1..=12 {
        std::fs::create_dir(running.fixture.join(format!("f{n:02}"))).unwrap();
    }
    for inner in ["inner1", "inner2", "other"] {
        std::fs::create_dir(running.fixture.join("f10").join(inner)).unwrap();
    }
    let settings = ahjo_testkit::fresh_dir("folder-click-settings").join("app.json");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, path) = (running.url.clone(), settings.clone());
    let (_shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[terminals], Some(url), Some(path), window, cx)
    });
    until(cx, "fake harness offered", |cx| {
        cx.debug_bounds("harness-0-fake").is_some()
    });
    click(cx, "harness-0-fake".into());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.update(|window, cx| {
        page.update(cx, |p, cx| {
            p.launchers[0].update(cx, |l, cx| l.focus_first(window, cx))
        })
    });
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(&format!("{}/", running.fixture.display()));
    let row = |name: &str| -> &'static str {
        let path = running.fixture.join(name);
        Box::leak(format!("folder-row-0-{}", path.display()).into_boxed_str())
    };
    until(cx, "the folders listed", |cx| {
        cx.debug_bounds(row("f12")).is_some()
    });
    let list = cx.debug_bounds("folder-list-0").unwrap();
    let in_view = |cx: &mut VisualTestContext, name: &str| {
        cx.debug_bounds(row(name))
            .is_some_and(|r| list.contains(&r.center()))
    };
    assert!(!in_view(cx, "f10"), "f10 starts below the list's fold");
    let fields = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, cx| p.launchers[0].read(cx).fields_scroll.offset())
    };
    let before = fields(cx);
    cx.simulate_event(gpui::ScrollEvent {
        position: list.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(-1000.))),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    until(cx, "f10 scrolled into the list", |cx| in_view(cx, "f10"));
    assert_eq!(
        fields(cx),
        before,
        "the wheel over the rows moved the fields"
    );
    // The wheel is the pointer's doing: the row it brought under the
    // still pointer is the one lit, as if the pointer had moved there.
    let under = (1..=12)
        .map(|n| format!("f{n:02}"))
        .find(|name| {
            cx.debug_bounds(row(name))
                .is_some_and(|r| r.contains(&list.center()))
        })
        .expect("a row under the pointer");
    let lit: &'static str = Box::leak(
        format!("folder-lit-0-{}", running.fixture.join(&under).display()).into_boxed_str(),
    );
    until(cx, "the row under the pointer lit", |cx| {
        cx.debug_bounds(lit).is_some()
    });

    let at = cx.debug_bounds(row("f10")).unwrap().center();
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.simulate_mouse_down(at, gpui::MouseButton::Left, Modifiers::none());
    // A frame drawn between the press and the release.
    until(cx, "a frame after the press", |_| true);
    until(cx, "another frame", |_| true);
    cx.simulate_mouse_up(at, gpui::MouseButton::Left, Modifiers::none());
    until(cx, "f10's folders listed", |cx| {
        cx.debug_bounds(row("f10/inner1")).is_some()
    });
    assert!(cx.debug_bounds(row("f12")).is_none(), "f10 was gone into");

    // The field kept the keyboard: typing narrows f10's folders.
    cx.simulate_input("in");
    until(cx, "typing narrowed the folders", |cx| {
        cx.debug_bounds(row("f10/other")).is_none() && cx.debug_bounds(row("f10/inner2")).is_some()
    });
    // The pointer lights inner1; Down goes on from it to inner2, Enter
    // takes it into the field and the button names it, and Enter again
    // launches there.
    let inner1 = cx.debug_bounds(row("f10/inner1")).unwrap().center();
    cx.simulate_mouse_move(inner1, None, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_keystrokes("down");
    let inner2: &'static str = Box::leak(
        format!(
            "folder-lit-0-{}",
            running.fixture.join("f10/inner2").display()
        )
        .into_boxed_str(),
    );
    until(cx, "Down lit inner2", |cx| {
        cx.debug_bounds(inner2).is_some()
    });
    cx.simulate_keystrokes("enter");
    until(cx, "the button names the folder taken", |cx| {
        cx.debug_bounds("launch-label-0-Launch fake in inner2")
            .is_some()
    });
    cx.simulate_keystrokes("enter");
    let chosen = running.fixture.join("f10").join("inner2");
    until(cx, "agent started in the folder lit", |_| {
        std::fs::read_to_string(running.fixture.join("runs")).is_ok_and(|runs| {
            runs.lines().any(|line| {
                line.split_once('|').is_some_and(|(folder, _)| {
                    std::path::Path::new(folder).canonicalize().ok() == chosen.canonicalize().ok()
                })
            })
        })
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// The pointer passing over the launcher's folders lights a row and does
/// nothing more: the button, the session's name and where a launch goes
/// stay the folder the field shows (ahjo-9exi). The button and the name
/// once followed every row the pointer crossed, and Enter launched in the
/// row last crossed. Enter on a lit row now takes it into the field, and
/// the launch goes where the field then shows, under its name.
#[gpui::test]
fn a_folder_the_pointer_passes_over_is_not_where_the_launch_goes(cx: &mut TestAppContext) {
    let Some(running) = start_with_restart_harness("terminals-folder-hover", true, true) else {
        return;
    };
    for n in 1..=3 {
        std::fs::create_dir(running.fixture.join(format!("f{n:02}"))).unwrap();
    }
    let settings = ahjo_testkit::fresh_dir("folder-hover-settings").join("app.json");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, path) = (running.url.clone(), settings.clone());
    let (_shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[terminals], Some(url), Some(path), window, cx)
    });
    until(cx, "fake harness offered", |cx| {
        cx.debug_bounds("harness-0-fake").is_some()
    });
    click(cx, "harness-0-fake".into());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.update(|window, cx| {
        page.update(cx, |p, cx| {
            p.launchers[0].update(cx, |l, cx| l.focus_first(window, cx))
        })
    });
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(&format!("{}/", running.fixture.display()));
    let row = |name: &str| -> &'static str {
        let path = running.fixture.join(name);
        Box::leak(format!("folder-row-0-{}", path.display()).into_boxed_str())
    };
    until(cx, "the folders listed", |cx| {
        cx.debug_bounds(row("f02")).is_some()
    });
    let here = running
        .fixture
        .file_name()
        .unwrap()
        .to_string_lossy()
        .to_string();
    let label: &'static str =
        Box::leak(format!("launch-label-0-Launch fake in {here}").into_boxed_str());
    until(cx, "the button names the folder typed", |cx| {
        cx.debug_bounds(label).is_some()
    });
    let f02 = cx.debug_bounds(row("f02")).unwrap().center();
    cx.simulate_mouse_move(f02, None, Modifiers::none());
    let lit: &'static str = Box::leak(
        format!("folder-lit-0-{}", running.fixture.join("f02").display()).into_boxed_str(),
    );
    until(cx, "the row under the pointer lit", |cx| {
        cx.debug_bounds(lit).is_some()
    });
    assert!(
        cx.debug_bounds(label).is_some(),
        "the pointer over f02 changed where the launch goes"
    );
    // Enter takes the lit row: the field and the button show it, and
    // nothing launches yet.
    let f03 = cx.debug_bounds(row("f03")).unwrap().center();
    cx.simulate_mouse_move(f03, None, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    until(cx, "the button names the folder Enter took", |cx| {
        cx.debug_bounds("launch-label-0-Launch fake in f03")
            .is_some()
    });
    for _ in 0..5 {
        until(cx, "a frame", |_| true);
    }
    assert!(
        !running.fixture.join("runs").exists(),
        "Enter on a lit row launched before the field showed it"
    );
    scroll_to_launch(cx, "launcher-scroll-0");
    until(cx, "launch available", |cx| {
        cx.debug_bounds("launch-0")
            .zip(cx.debug_bounds("launcher-scroll-0"))
            .is_some_and(|(button, viewport)| viewport.contains(&button.center()))
    });
    click(cx, "launch-0".into());
    let want = running.fixture.join("f03").canonicalize().unwrap();
    until(cx, "agent started in the folder the field showed", |_| {
        std::fs::read_to_string(running.fixture.join("runs")).is_ok_and(|runs| {
            runs.lines().any(|line| {
                line.split_once('|').is_some_and(|(folder, _)| {
                    std::path::Path::new(folder).canonicalize().ok().as_ref() == Some(&want)
                })
            })
        })
    });
    let runs = std::fs::read_to_string(running.fixture.join("runs")).unwrap();
    assert_eq!(runs.lines().count(), 1, "one launch: {runs}");
    until(
        cx,
        "the session named after the folder the field showed",
        |_| {
            tmux(&running, &["list-sessions", "-F", "#{session_name}"])
                .lines()
                .any(|s| s == "f03")
        },
    );
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Opens the app on `running` with the fake harness chosen and `folder`
/// typed into the first launcher's Folder field, the keyboard there.
fn launcher_in<'a>(
    cx: &'a mut TestAppContext,
    running: &Running,
    settings: &std::path::Path,
    folder: &std::path::Path,
) -> &'a mut VisualTestContext {
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, path) = (running.url.clone(), settings.to_path_buf());
    let (_shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[terminals], Some(url), Some(path), window, cx)
    });
    until(cx, "fake harness offered", |cx| {
        cx.debug_bounds("harness-0-fake").is_some()
    });
    click(cx, "harness-0-fake".into());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.update(|window, cx| {
        page.update(cx, |p, cx| {
            p.launchers[0].update(cx, |l, cx| l.focus_first(window, cx))
        })
    });
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(&folder.display().to_string());
    let name = folder.file_name().unwrap().to_string_lossy().to_string();
    let label: &'static str =
        Box::leak(format!("launch-label-0-Launch fake in {name}").into_boxed_str());
    until(cx, "the button names the folder typed", |cx| {
        cx.debug_bounds(label).is_some()
    });
    cx
}

fn sessions_named(running: &Running, family: &str) -> Vec<String> {
    tmux(running, &["list-sessions", "-F", "#{session_name}"])
        .lines()
        .filter(|s| *s == family || s.starts_with(&format!("{family}-")))
        .map(str::to_string)
        .collect()
}

/// Enter pressed again before the node answers launches nothing more, and
/// the window's next launcher carries no refusal of a second try
/// (ahjo-4k78.1). Twice over: the first "New session here" points the
/// launcher at its node, which clears its problem line anyway.
#[gpui::test]
fn enter_pressed_twice_launches_once(cx: &mut TestAppContext) {
    let Some(running) = start_with_restart_harness("terminals-launch-once", true, true) else {
        return;
    };
    for name in ["once", "again"] {
        std::fs::create_dir(running.fixture.join(name)).unwrap();
    }
    let settings = ahjo_testkit::fresh_dir("launch-once-settings").join("app.json");
    let cx = launcher_in(cx, &running, &settings, &running.fixture.join("once"));
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let new_session_here = |cx: &mut VisualTestContext, shown: &str| {
        let key = Key {
            node: running.node.clone(),
            user: String::new(),
            name: shown.into(),
        };
        let here = page.read_with(cx, |p, _| {
            p.session_menu(0, &key)
                .into_iter()
                .find(|r| r.label == "New session here")
                .expect("the window's menu offers it")
                .run
                .unwrap()
        });
        cx.update(|window, cx| here(window, cx));
        until(cx, "the window's launcher again", |cx| {
            cx.debug_bounds("launch-0").is_some()
        });
    };
    for (round, name) in ["once", "again"].into_iter().enumerate() {
        if round > 0 {
            cx.simulate_keystrokes("ctrl-a");
            cx.simulate_input(&running.fixture.join(name).display().to_string());
            let label: &'static str =
                Box::leak(format!("launch-label-0-Launch fake in {name}").into_boxed_str());
            until(cx, "the button names the folder typed", |cx| {
                cx.debug_bounds(label).is_some()
            });
        }
        cx.simulate_keystrokes("enter enter");
        // Both Enters are handled before the node can answer the first.
        let sent = page.read_with(cx, |p, _| p.launches.len());
        assert!(sent <= 1, "{sent} launches sent for one launcher");
        until(cx, "the session launched", |_| {
            !sessions_named(&running, name).is_empty()
        });
        // A second launch, had one gone out, answers well within this.
        std::thread::sleep(Duration::from_millis(1500));
        for _ in 0..5 {
            until(cx, "a frame", |_| true);
        }
        assert_eq!(sessions_named(&running, name), [name]);
        new_session_here(cx, name);
        assert!(
            cx.debug_bounds("launch-problem-0").is_none(),
            "a second launch left its refusal on the launcher"
        );
    }
    let runs = std::fs::read_to_string(running.fixture.join("runs")).unwrap();
    assert_eq!(runs.lines().count(), 2, "one launch each: {runs}");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// The launch takes the name the Name field shows: what it holds, never
/// changed under the keyboard, else the suggestion it shows dim when
/// emptied (ahjo-4k78.1).
#[gpui::test]
fn the_name_field_shows_the_name_the_launch_takes(cx: &mut TestAppContext) {
    let Some(running) = start_with_restart_harness("terminals-launch-name", true, true) else {
        return;
    };
    let folder = running.fixture.join("named");
    std::fs::create_dir(&folder).unwrap();
    let settings = ahjo_testkit::fresh_dir("launch-name-settings").join("app.json");
    let cx = launcher_in(cx, &running, &settings, &folder);
    until(cx, "the name suggested", |cx| {
        cx.debug_bounds("launch-name-0-named").is_some()
    });
    // Tab goes on to Flags; Shift+Tab back to Folder, and round to Name.
    cx.simulate_keystrokes("tab shift-tab shift-tab");
    // Another hand takes the shown name while the keyboard is in Name: the
    // field stays as the user sees it, and Enter is refused as taken.
    tmux(&running, &["new-session", "-d", "-s", "named"]);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "the app sees the session", |cx| {
        page.read_with(cx, |p, _| {
            p.fleet
                .session(&Key {
                    node: running.node.clone(),
                    user: String::new(),
                    name: "named".into(),
                })
                .is_some()
        })
    });
    assert!(
        cx.debug_bounds("launch-name-0-named").is_some(),
        "the Name field changed under the keyboard"
    );
    cx.simulate_keystrokes("enter");
    until(cx, "refused as taken", |cx| {
        cx.debug_bounds("launch-problem-0").is_some()
    });
    assert_eq!(sessions_named(&running, "named"), ["named"]);
    // Emptied, it shows the name it launches, dim.
    cx.simulate_keystrokes("backspace");
    until(cx, "the next free name shown", |cx| {
        cx.debug_bounds("launch-name-0-named-2").is_some()
    });
    cx.simulate_keystrokes("enter");
    until(cx, "launched under the name shown", |_| {
        sessions_named(&running, "named").contains(&"named-2".to_string())
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Keys typed right after Enter, before the node has answered the launch,
/// reach the session it starts, and the Name field keeps the name it
/// launched while its session is listed first (ahjo-zrjt, ahjo-62zg).
#[gpui::test]
fn keys_typed_while_a_launch_is_pending_reach_its_session(cx: &mut TestAppContext) {
    let Some(running) = start_with_restart_harness("terminals-launch-typed", true, true) else {
        return;
    };
    let folder = running.fixture.join("typed");
    std::fs::create_dir(&folder).unwrap();
    let settings = ahjo_testkit::fresh_dir("launch-typed-settings").join("app.json");
    let cx = launcher_in(cx, &running, &settings, &folder);
    until(cx, "the name suggested", |cx| {
        cx.debug_bounds("launch-name-0-typed").is_some()
    });
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let gate = gate_new_shells(&running);
    // The second Enter is the first pressed twice: it is not for the program.
    cx.simulate_keystrokes("enter enter");
    until(cx, "the session listed, its launch unanswered", |cx| {
        gate.exists()
            && page.read_with(cx, |p, _| {
                p.launches.len() == 1 && p.fleet.all.iter().any(|s| s.name == "typed")
            })
    });
    for _ in 0..3 {
        until(cx, "a frame", |_| true);
        assert!(
            cx.debug_bounds("launch-name-0-typed").is_some(),
            "the Name field changed under its own launch"
        );
    }
    cx.simulate_input("early words");
    cx.simulate_keystrokes("backspace");
    // Another session put in the window takes its own keys.
    let alpha = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "alpha".into(),
    };
    page.update(cx, |p, cx| {
        p.settings.workspace.bind_in(0, 0, alpha.clone(), None);
        p.sync(cx);
        cx.notify();
    });
    until(cx, "alpha in the window", |cx| {
        page.read_with(cx, |p, _| p.slot_pane(0).is_some())
    });
    cx.simulate_input("for-alpha");
    until(cx, "alpha took its keys", |_| {
        tmux(&running, &["capture-pane", "-p", "-t", "alpha"]).contains("for-alpha")
    });
    page.update(cx, |p, cx| {
        p.settings.workspace.unbind(0, &alpha);
        p.sync(cx);
        cx.notify();
    });
    tmux(&running, &["wait-for", "-S", "launch-status-release"]);
    until(cx, "the held keys in the session's terminal", |_| {
        let text = tmux(&running, &["capture-pane", "-p", "-t", "typed"]);
        assert!(!text.contains("for-alpha"), "alpha's keys went astray");
        text.contains("early word")
    });
    assert_eq!(sessions_named(&running, "typed"), ["typed"]);
    // What is typed now goes straight on.
    cx.simulate_input("-late");
    until(cx, "later keys follow", |_| {
        let text = tmux(&running, &["capture-pane", "-p", "-t", "typed"]);
        text.find("early word") < text.find("-late")
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Words typed while an agent starts that quits at once are not run by the
/// shell it leaves, nor is what is typed before the node says so, and the
/// user is told (ahjo-6h05).
#[gpui::test]
fn keys_typed_for_an_agent_that_quits_are_not_run(cx: &mut TestAppContext) {
    let Some(running) = start_with_restart_harness("terminals-launch-quits", true, true) else {
        return;
    };
    let fake = running.fixture.join("fake");
    ahjo_testkit::tmux::write_script(&fake, "#!/bin/sh\nexit 1\n");
    let folder = running.fixture.join("quits");
    std::fs::create_dir(&folder).unwrap();
    let settings = ahjo_testkit::fresh_dir("launch-quits-settings").join("app.json");
    let cx = launcher_in(cx, &running, &settings, &folder);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let gate = gate_new_shells(&running);
    cx.simulate_keystrokes("enter");
    until(cx, "the session listed, its launch unanswered", |cx| {
        gate.exists()
            && page.read_with(cx, |p, _| {
                p.launches.len() == 1 && p.fleet.all.iter().any(|s| s.name == "quits")
            })
    });
    cx.simulate_input("touch held");
    cx.simulate_keystrokes("enter");
    tmux(&running, &["wait-for", "-S", "launch-status-release"]);
    until(cx, "the words on their way", |cx| {
        page.read_with(cx, |p, cx| p.launches.is_empty() && p.holds_typing(cx))
    });
    cx.simulate_input("touch rest");
    cx.simulate_keystrokes("enter");
    until(cx, "told", |cx| {
        cx.update(|window, cx| {
            let shell = window.root::<ahjo_app_shell::Shell>().flatten().unwrap();
            let status = shell.read(cx).hub().read(cx).frame.read(cx).status.clone();
            status.is_some_and(|s| s.failure && s.text.contains("did not get what you typed"))
        })
    });
    // The shell itself still takes what is typed once the typing for the
    // agent has paused (the node's TYPING_PAUSE, 2 s).
    std::thread::sleep(Duration::from_millis(2500));
    cx.simulate_input("touch after");
    cx.simulate_keystrokes("enter");
    until(cx, "the shell runs what is typed to it", |_| {
        folder.join("after").exists()
    });
    assert!(!folder.join("held").exists());
    assert!(!folder.join("rest").exists());
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A shell launched as one gets every key typed while it started, the ones
/// that only edit its line too (ahjo-6h05).
#[gpui::test]
fn a_launched_shell_gets_the_keys_themselves(cx: &mut TestAppContext) {
    let Some(running) = start_with_restart_harness("terminals-launch-shell", true, true) else {
        return;
    };
    let folder = running.fixture.join("plain");
    std::fs::create_dir(&folder).unwrap();
    let settings = ahjo_testkit::fresh_dir("launch-shell-settings").join("app.json");
    let cx = launcher_in(cx, &running, &settings, &folder);
    click(cx, "harness-0-shell".into());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.update(|window, cx| {
        page.update(cx, |p, cx| {
            p.launchers[0].update(cx, |l, cx| l.focus_first(window, cx))
        })
    });
    until(cx, "a frame", |_| true);
    // Not parked in between, so the answer cannot have come yet.
    cx.update(|window, cx| window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx));
    cx.update(|_, cx| {
        page.update(cx, |p, cx| {
            for keys in ["touch ab", "\x1b[D", "x", "\r"] {
                p.send_input(keys.as_bytes(), cx);
            }
        });
        assert!(page.read(cx).holds_typing(cx), "held for the shell");
    });
    until(cx, "the shell runs the edited line", |_| {
        folder.join("axb").exists()
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A launch the node refuses gives the keyboard back to its launcher
/// (ahjo-zrjt).
#[gpui::test]
fn a_refused_launch_gives_the_keyboard_back(cx: &mut TestAppContext) {
    let Some(running) = start_with_restart_harness("terminals-launch-back", true, true) else {
        return;
    };
    let folder = running.fixture.join("back");
    std::fs::create_dir(&folder).unwrap();
    let settings = ahjo_testkit::fresh_dir("launch-back-settings").join("app.json");
    let cx = launcher_in(cx, &running, &settings, &folder);
    until(cx, "the name suggested", |cx| {
        cx.debug_bounds("launch-name-0-back").is_some()
    });
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let in_launcher = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let launcher = page.read(cx).launchers[0].clone();
            launcher.read(cx).holds_keyboard(window, cx)
        })
    };
    std::fs::remove_dir(&folder).unwrap();
    // Not parked in between, so the answer cannot have come yet.
    cx.update(|window, cx| window.dispatch_keystroke(gpui::Keystroke::parse("enter").unwrap(), cx));
    assert!(!in_launcher(cx), "the keyboard is the session's");
    until(cx, "refused", |cx| {
        cx.debug_bounds("launch-problem-0").is_some()
    });
    assert!(in_launcher(cx), "the keyboard is not back in the launcher");
    assert!(sessions_named(&running, "back").is_empty());
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn launcher_completes_recent_folder_before_starting_agent(cx: &mut TestAppContext) {
    let Some(running) = start_with_restart_harness("terminals-folder-journey", true, true) else {
        return;
    };
    let settings = ahjo_testkit::fresh_dir("folder-journey-settings").join("app.json");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, path) = (running.url.clone(), settings.clone());
    let (_shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[terminals], Some(url), Some(path), window, cx)
    });
    until(cx, "fake harness offered", |cx| {
        cx.debug_bounds("harness-0-fake").is_some()
    });
    click(cx, "harness-0-fake".into());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.update(|window, cx| {
        page.update(cx, |p, cx| {
            p.launchers[0].update(cx, |l, cx| l.focus_first(window, cx))
        })
    });
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("flags-ui-");
    cx.simulate_keystrokes("tab");
    scroll_to_launch(cx, "launcher-scroll-0");
    until(cx, "launch available", |cx| {
        cx.debug_bounds("launch-0")
            .zip(cx.debug_bounds("launcher-scroll-0"))
            .is_some_and(|(button, viewport)| viewport.contains(&button.center()))
    });
    click(cx, "launch-0".into());
    let expected = format!("{}|--marker", running.fixture.display());
    until(cx, "agent started in the completed folder", |_| {
        std::fs::read_to_string(running.fixture.join("runs")).is_ok_and(|s| s.contains(&expected))
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Adds the session whose row is `row` on Send's To line, with the mouse: its
/// list shows once the line is pressed, and not before.
fn add_to_send(cx: &mut VisualTestContext, row: String) {
    let drawn: &'static str = Box::leak(row.clone().into_boxed_str());
    assert!(cx.debug_bounds(drawn).is_none(), "{row} shows at rest");
    let line = ahjo_testkit::app::held_still(cx, "send-to");
    cx.simulate_click(
        gpui::point(line.right() - px(12.), line.bottom() - px(8.)),
        Modifiers::none(),
    );
    until(cx, &row, |cx| cx.debug_bounds(drawn).is_some());
    click(cx, row);
}

/// Send opened from alpha carries its identity when beta is added.
#[gpui::test]
fn terminal_send_carries_source_reference_to_another_session(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-source") else {
        return;
    };
    let received = running.fixture.join("source-reference");
    tmux(
        &running,
        &[
            "send-keys",
            "-t",
            "beta",
            &format!("cat > '{}'", received.display()),
            "Enter",
        ],
    );
    let (_shell, cx, settings) = open_with_alpha(&running, "send-source", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    cx.simulate_keystrokes("ctrl-shift-enter");
    until(cx, "Send opened from terminal", |cx| {
        cx.debug_bounds("send-go").is_some()
    });
    let beta = format!("send-target-{}::beta", running.node);
    add_to_send(cx, beta);
    click(cx, "send-go".into());
    // Named by its name and where it runs, never by the node's id.
    until(cx, "source reference delivered to beta", |_| {
        std::fs::read_to_string(&received)
            .is_ok_and(|s| s.contains("session alpha on ") && !s.contains("::alpha"))
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A window's Send hands its session over to another session, its own taken
/// off the To line: the line naming it goes there.
#[gpui::test]
fn window_send_hands_its_session_to_another_picked_instead(cx: &mut TestAppContext) {
    let Some(running) = start("window-send-source") else {
        return;
    };
    let received = running.fixture.join("window-source");
    tmux(
        &running,
        &[
            "send-keys",
            "-t",
            "beta",
            &format!("cat > '{}'", received.display()),
            "Enter",
        ],
    );
    let (_shell, cx, settings) = open_with_alpha(&running, "window-send-source", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "beta is listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    click(cx, "window-send-0".into());
    until(cx, "Send aimed at alpha", |cx| {
        cx.debug_bounds("send-aimed-alpha").is_some()
    });
    let target = format!("send-target-{}::beta", running.node);
    add_to_send(cx, target);
    until(cx, "beta added", |cx| {
        cx.debug_bounds("send-aimed-alpha,beta").is_some()
    });
    click(cx, format!("send-drop-{}::alpha", running.node));
    until(cx, "Send aimed at beta instead", |cx| {
        cx.debug_bounds("send-aimed-beta").is_some()
    });
    assert!(
        cx.debug_bounds("send-reference").is_some(),
        "the line naming alpha goes to beta"
    );
    click(cx, "send-go".into());
    until(cx, "source reference reaches beta", |_| {
        std::fs::read_to_string(&received).is_ok_and(|s| s.contains("session alpha on "))
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// What is on alpha's screen now, read from tmux.
fn alpha_screen(running: &Running) -> String {
    tmux(running, &["capture-pane", "-p", "-t", "alpha"])
}

/// Send opened from a session (its window's Send, Ctrl+Shift+Enter in its terminal)
/// is aimed at that session, named on the To line, and sends into its
/// pane: the session it came from never has to be picked.
#[gpui::test]
fn send_opened_from_a_session_is_aimed_at_it_and_delivers_there(cx: &mut TestAppContext) {
    let Some(running) = start("send-from-session") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-from-session", cx);
    click(cx, "window-send-0".into());
    until(cx, "Send aimed at alpha", |cx| {
        cx.debug_bounds("send-aimed-alpha").is_some()
    });
    assert!(
        cx.debug_bounds("send-reference").is_none(),
        "alpha is not sent its own name"
    );
    cx.simulate_input("echo window-sent-$((6*7))");
    cx.simulate_keystrokes("enter");
    until(cx, "the message run in alpha's pane", |_| {
        alpha_screen(&running).contains("window-sent-42")
    });
    until(cx, "the drawer to close once sent", |cx| {
        cx.debug_bounds("send-go").is_none()
    });
    // Ctrl+Shift+Enter in alpha's terminal opens it the same way.
    cx.simulate_keystrokes("ctrl-shift-enter");
    until(cx, "Send aimed at alpha again", |cx| {
        cx.debug_bounds("send-aimed-alpha").is_some()
    });
    cx.simulate_input("echo chord-sent-$((6*7))");
    cx.simulate_keystrokes("enter");
    until(cx, "the second message run in alpha's pane", |_| {
        alpha_screen(&running).contains("chord-sent-42")
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A point in the Send drawer where nothing but the drawer is: its edge,
/// right of the message (its left one drags the panel's width).
fn send_blank(cx: &mut VisualTestContext) -> gpui::Point<gpui::Pixels> {
    let drawer = ahjo_testkit::app::held_still(cx, "send-drawer");
    gpui::point(drawer.right() - px(5.), drawer.center().y)
}

/// Send lies beside the windows and never traps the keyboard: a click on a
/// terminal gives it every key, Escape too, while Send stays open with its
/// draft; a click back in Send goes on with the draft.
#[gpui::test]
fn a_terminal_clicked_beside_send_takes_the_keys_and_send_keeps_its_draft(cx: &mut TestAppContext) {
    let Some(running) = start("send-beside") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-beside", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let typed = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, cx| p.send_message.read(cx).text.clone())
    };
    click(cx, "window-send-0".into());
    until(cx, "the Send drawer", |cx| {
        cx.debug_bounds("send-go").is_some()
    });
    cx.update(|window, cx| {
        page.update(cx, |p, cx| {
            ahjo_app_kit::widgets::field::focus(&p.send_message, window, cx)
        })
    });
    cx.simulate_input("half a thought");
    assert_eq!(typed(cx), "half a thought");
    let body = page
        .read_with(cx, |p, _| p.geo.borrow()[0].body)
        .expect("alpha's window");
    cx.simulate_click(body.center(), Modifiers::none());
    cx.simulate_input("echo beside-$((6*7))");
    cx.simulate_keystrokes("enter");
    until(cx, "what was typed run in alpha", |_| {
        alpha_screen(&running).contains("beside-42")
    });
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("send-go").is_some(),
        "Escape in the terminal is the program's: Send stays open"
    );
    assert_eq!(typed(cx), "half a thought", "the draft is kept");
    let blank = send_blank(cx);
    cx.simulate_click(blank, Modifiers::none());
    cx.simulate_input(", finished");
    assert_eq!(typed(cx), "half a thought, finished");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Files dropped on Send are attached: one from this computer (the
/// system's drop) is copied to the target's node, one dragged from the
/// Files page goes as its path there; both paths follow into the session.
#[gpui::test]
fn files_dropped_on_send_are_attached_and_reach_the_session(cx: &mut TestAppContext) {
    let Some(running) = start_config("send-drops", false, false, true, false) else {
        return;
    };
    let received = running.fixture.join("received");
    let on_node = running.fixture.join("on-node.txt");
    std::fs::write(&on_node, "on the node").unwrap();
    let computer = std::env::temp_dir().join(format!("ahjo-send-drops-{}", std::process::id()));
    std::fs::create_dir_all(&computer).unwrap();
    let local = computer.join("from-computer.txt");
    std::fs::write(&local, "from the computer").unwrap();
    tmux(
        &running,
        &[
            "send-keys",
            "-t",
            "alpha",
            &format!("cat > '{}'", received.display()),
            "Enter",
        ],
    );
    let (_shell, cx, settings) = open_pages_with_alpha(
        &running,
        "send-drops",
        &[terminals, toy, ahjo_files_app::build],
        cx,
    );
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let attached = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| p.send.files.len());
    click(cx, "window-send-0".into());
    until(cx, "the Send drawer", |cx| {
        cx.debug_bounds("send-go").is_some()
    });
    let at = send_blank(cx);
    cx.simulate_event(gpui::FileDropEvent::Entered {
        position: at,
        paths: gpui::ExternalPaths(std::iter::once(local.clone()).collect()),
    });
    cx.simulate_event(gpui::FileDropEvent::Submit { position: at });
    until(cx, "the computer's file attached", |cx| attached(cx) == 1);
    // One panel: Send stays beside the Files page, whose file is dragged.
    let files = _shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("files", &[]));
    cx.update(|_, cx| files.show(cx));
    until(cx, "the node's file on the Files page", |cx| {
        cx.debug_bounds("file-row-on-node.txt").is_some()
    });
    let from = cx.debug_bounds("file-row-on-node.txt").unwrap().center();
    let at = send_blank(cx);
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        gpui::point(from.x - px(40.), from.y + px(10.)),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(at, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(at, gpui::MouseButton::Left, Modifiers::none());
    until(cx, "the node's file attached", |cx| attached(cx) == 2);
    click(cx, "send-go".into());
    let on_node_line = format!("- {}", on_node.display());
    let mut copied = std::path::PathBuf::new();
    until(cx, "both paths in the session", |_| {
        let Ok(text) = std::fs::read_to_string(&received) else {
            return false;
        };
        let Some(path) = text
            .lines()
            .filter_map(|line| line.strip_prefix("- "))
            .find(|p| {
                p.ends_with("from-computer.txt") && !p.starts_with(&*computer.to_string_lossy())
            })
        else {
            return false;
        };
        copied = path.into();
        text.lines().any(|line| line == on_node_line)
    });
    assert_eq!(
        std::fs::read_to_string(&copied).unwrap(),
        "from the computer",
        "the computer's file copied to the node"
    );
    let _ = std::fs::remove_dir_all(computer);
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// ahjo-88tt.25, ahjo-61vi: the node attached after bash enabled
/// bracketed paste. The clipboard and surrounding keys stay on one draft.
fn paste_at_existing_prompt(cx: &mut TestAppContext, escape: bool) {
    let Some(running) = start_config("late-paste", false, false, false, true) else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "late-paste", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let body = page.read_with(cx, |p, _| p.geo.borrow()[0].body.unwrap());
    cx.simulate_click(body.center(), Modifiers::none());
    cx.simulate_input("echo ");
    if escape {
        cx.simulate_keystrokes("escape");
    }
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("one\necho two".into()));
    cx.simulate_keystrokes("ctrl-v");
    cx.simulate_input("-last");
    until(cx, "the key after the paste", |_| {
        alpha_screen(&running).contains("-last")
    });
    assert_eq!(alpha_screen(&running), "ready> echo one\necho two-last");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn a_paste_between_keys_stays_whole_after_late_attach(cx: &mut TestAppContext) {
    paste_at_existing_prompt(cx, false);
}

#[gpui::test]
fn a_paste_after_escape_stays_whole_after_late_attach(cx: &mut TestAppContext) {
    paste_at_existing_prompt(cx, true);
}

/// A paste of more than five lines in a session's terminal is a message
/// for that session: Send opens aimed at it with the clipboard's text in
/// the message, ready to send, and the program gets nothing until it is
/// sent; a middle click pastes the same way. Five lines or fewer go into
/// the program as a paste, and Shift+Insert pastes anything there (AH40).
/// Once it has arrived, the word that says so offers Peek at alpha.
#[gpui::test]
fn a_long_paste_in_a_terminal_opens_send_and_a_short_one_goes_in(cx: &mut TestAppContext) {
    let Some(running) = start("send-paste") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-paste", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let typed = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, cx| p.send_message.read(cx).text.clone())
    };
    let body = page
        .read_with(cx, |p, _| p.geo.borrow()[0].body)
        .expect("alpha's window");
    // A command and `extra` lines that do nothing.
    let lines = |word: &str, extra: usize| {
        let mut text = format!("echo {word}-$((6*7))");
        for n in 0..extra {
            text.push_str(&format!("\n: {n}"));
        }
        text
    };

    cx.simulate_click(body.center(), Modifiers::none());
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(lines("six", 5)));
    cx.simulate_keystrokes("ctrl-v");
    until(cx, "Send aimed at alpha", |cx| {
        cx.debug_bounds("send-aimed-alpha").is_some()
    });
    assert_eq!(typed(cx), lines("six", 5));
    assert!(!alpha_screen(&running).contains("six-"), "not yet in alpha");
    cx.simulate_keystrokes("enter");
    until(cx, "the paste sent into alpha and run", |_| {
        alpha_screen(&running).contains("six-42")
    });
    until(cx, "Send closed once sent", |cx| {
        cx.debug_bounds("send-go").is_none()
    });
    click(cx, "status-action".into());
    until(cx, "Peek at alpha from the word it arrived", |cx| {
        page.read_with(cx, |p, _| {
            p.peek.as_ref().is_some_and(|peek| peek.key.name == "alpha")
        })
    });
    cx.simulate_keystrokes("shift-escape");
    until(cx, "Peek closed", |cx| {
        page.read_with(cx, |p, _| p.peek.is_none())
    });

    cx.simulate_click(body.center(), Modifiers::none());
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(lines("five", 4)));
    cx.simulate_keystrokes("ctrl-v");
    cx.simulate_keystrokes("enter");
    until(cx, "five lines pasted into alpha itself", |_| {
        alpha_screen(&running).contains("five-42")
    });
    assert!(cx.debug_bounds("send-go").is_none(), "Send stays shut");

    cx.write_to_clipboard(gpui::ClipboardItem::new_string(lines("middle", 5)));
    cx.simulate_mouse_down(body.center(), gpui::MouseButton::Middle, Modifiers::none());
    cx.simulate_mouse_up(body.center(), gpui::MouseButton::Middle, Modifiers::none());
    until(cx, "a middle click opens Send with it", |cx| {
        cx.debug_bounds("send-aimed-alpha").is_some() && typed(cx) == lines("middle", 5)
    });
    assert!(!alpha_screen(&running).contains("middle-"), "not in alpha");
    cx.simulate_keystrokes("escape");
    until(cx, "Send put away", |cx| {
        cx.debug_bounds("send-go").is_none()
    });

    cx.simulate_click(body.center(), Modifiers::none());
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(lines("raw", 5)));
    cx.simulate_keystrokes("shift-insert");
    cx.simulate_keystrokes("enter");
    until(cx, "Shift+Insert pasted into alpha itself", |_| {
        alpha_screen(&running).contains("raw-42")
    });
    assert!(cx.debug_bounds("send-go").is_none(), "Send stays shut");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Each session has its own Send draft: what was written and attached for
/// alpha is not shown when Send opens for beta, which starts empty, and
/// comes back when Send opens for alpha again, even after beta's own draft
/// was sent (AH40).
#[gpui::test]
fn each_session_keeps_its_own_send_draft(cx: &mut TestAppContext) {
    let Some(running) = start("send-drafts") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-drafts", cx);
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    let key = |cx: &mut VisualTestContext, name: &str| {
        page.read_with(cx, |p, _| {
            p.fleet
                .all
                .iter()
                .find(|s| s.name == name)
                .map(Key::of)
                .unwrap()
        })
    };
    let (alpha, beta) = (key(cx, "alpha"), key(cx, "beta"));
    let draft = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, cx| {
            (p.send_message.read(cx).text.clone(), p.send.files.len())
        })
    };
    let open_for = |cx: &mut VisualTestContext, k: &Key| {
        cx.update(|window, cx| page.update(cx, |p, cx| p.open_send(k.clone(), window, cx)));
        let aimed: &'static str = Box::leak(format!("send-aimed-{}", k.name).into_boxed_str());
        until(cx, &format!("Send open for {}", k.name), |cx| {
            cx.debug_bounds(aimed).is_some()
        });
        cx.update(|window, cx| {
            page.update(cx, |p, cx| {
                ahjo_app_kit::widgets::field::focus(&p.send_message, window, cx)
            })
        });
    };
    let file = running.fixture.join("for-alpha.txt");
    std::fs::write(&file, "for alpha").unwrap();

    open_for(cx, &alpha);
    cx.simulate_input("for alpha");
    let at = send_blank(cx);
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.simulate_event(gpui::FileDropEvent::Entered {
        position: at,
        paths: gpui::ExternalPaths(std::iter::once(file.clone()).collect()),
    });
    cx.simulate_event(gpui::FileDropEvent::Submit { position: at });
    until(cx, "alpha's file attached", |cx| draft(cx).1 == 1);
    cx.simulate_keystrokes("escape");

    open_for(cx, &beta);
    assert_eq!(draft(cx), (String::new(), 0), "beta's draft is its own");
    cx.simulate_input("echo beta-$((6*7))");
    cx.simulate_keystrokes("escape");

    open_for(cx, &alpha);
    assert_eq!(draft(cx), ("for alpha".into(), 1), "alpha's draft back");

    open_for(cx, &beta);
    assert_eq!(draft(cx), ("echo beta-$((6*7))".into(), 0));
    cx.simulate_keystrokes("enter");
    until(cx, "beta's draft sent and run", |_| {
        tmux(&running, &["capture-pane", "-p", "-t", "beta"]).contains("beta-42")
    });
    until(cx, "Send closed once sent", |cx| {
        cx.debug_bounds("send-go").is_none()
    });

    open_for(cx, &beta);
    assert_eq!(draft(cx), (String::new(), 0), "beta's sent draft is gone");
    open_for(cx, &alpha);
    assert_eq!(draft(cx), ("for alpha".into(), 1), "alpha's still kept");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Files dropped on Peek open Send for the peeked session with them
/// attached, as a drop on its window does, and Peek makes way (AH40).
#[gpui::test]
fn files_dropped_on_peek_open_send_for_its_session(cx: &mut TestAppContext) {
    let Some(running) = start("send-peek-drop") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-peek-drop", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    let beta = page.read_with(cx, |p, _| {
        (p.fleet.all.iter())
            .find(|s| s.name == "beta")
            .map(Key::of)
            .unwrap()
    });
    cx.update(|window, cx| page.update(cx, |p, cx| p.open_peek(beta.clone(), window, cx)));
    until(cx, "Peek at beta", |cx| {
        cx.debug_bounds("peek-body").is_some()
    });
    let file = running.fixture.join("on-peek.txt");
    std::fs::write(&file, "dropped on Peek").unwrap();
    let at = cx.debug_bounds("peek-body").unwrap().center();
    cx.simulate_event(gpui::FileDropEvent::Entered {
        position: at,
        paths: gpui::ExternalPaths(std::iter::once(file.clone()).collect()),
    });
    cx.simulate_event(gpui::FileDropEvent::Submit { position: at });
    until(cx, "Send aimed at beta with the file", |cx| {
        cx.debug_bounds("send-aimed-beta").is_some()
            && page.read_with(cx, |p, _| p.send.files.len()) == 1
    });
    assert!(page.read_with(cx, |p, _| p.peek.is_none()), "Peek made way");
    cx.simulate_input("about it");
    assert_eq!(
        page.read_with(cx, |p, cx| p.send_message.read(cx).text.clone()),
        "about it",
        "the keyboard is in the message"
    );
    // A long paste in Peek does the same.
    cx.simulate_keystrokes("escape");
    cx.update(|window, cx| page.update(cx, |p, cx| p.open_peek(beta.clone(), window, cx)));
    until(cx, "Peek at beta again", |cx| {
        cx.debug_bounds("peek-body").is_some()
    });
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
        "\n: 1\n: 2\n: 3\n: 4\n: 5\n: 6".into(),
    ));
    cx.simulate_keystrokes("ctrl-v");
    until(cx, "Peek made way for Send", |cx| {
        page.read_with(cx, |p, _| p.peek.is_none()) && cx.debug_bounds("send-aimed-beta").is_some()
    });
    cx.simulate_input(" typed");
    assert!(
        page.read_with(cx, |p, cx| p
            .send_message
            .read(cx)
            .text
            .ends_with(": 6 typed")),
        "the paste and then the typing in the message"
    );
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Files dropped on a session's window open Send for that session with
/// them attached. Put away with Escape, Send keeps its message and files:
/// opened again they are there, until a send of them arrives. Its message
/// takes the room the panel leaves it.
#[gpui::test]
fn files_dropped_on_a_window_open_send_and_its_draft_outlives_escape(cx: &mut TestAppContext) {
    let Some(running) = start("send-window-drop") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-window-drop", cx);
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let typed = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, cx| p.send_message.read(cx).text.clone())
    };
    let attached = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| p.send.files.clone());
    let file = running.fixture.join("dropped.txt");
    std::fs::write(&file, "dropped on the window").unwrap();
    let body = page
        .read_with(cx, |p, _| p.geo.borrow()[0].body)
        .expect("alpha's window");
    cx.simulate_event(gpui::FileDropEvent::Entered {
        position: body.center(),
        paths: gpui::ExternalPaths(std::iter::once(file.clone()).collect()),
    });
    cx.simulate_event(gpui::FileDropEvent::Submit {
        position: body.center(),
    });
    until(cx, "Send aimed at alpha with the file", |cx| {
        cx.debug_bounds("send-aimed-alpha").is_some() && attached(cx).len() == 1
    });
    cx.simulate_input("about this file");
    assert_eq!(
        typed(cx),
        "about this file",
        "the keyboard is in the message"
    );
    let field = ahjo_testkit::app::held_still(cx, "send-body");
    let message = page
        .read_with(cx, |p, cx| p.send_message.read(cx).bounds())
        .expect("the message drawn");
    assert!(
        message.size.height > field.size.height / 3.,
        "the message takes the room left: {message:?} in {field:?}"
    );

    cx.simulate_keystrokes("escape");
    until(cx, "Send put away", |cx| {
        cx.debug_bounds("send-go").is_none()
    });
    cx.simulate_click(body.center(), Modifiers::none());
    cx.simulate_keystrokes("ctrl-shift-enter");
    until(cx, "Send open again", |cx| {
        cx.debug_bounds("send-aimed-alpha").is_some()
    });
    assert_eq!(typed(cx), "about this file", "the message kept");
    assert_eq!(attached(cx).len(), 1, "the file kept");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn absent_tab_chord_does_not_reach_the_terminal(cx: &mut TestAppContext) {
    let Some(running) = start("absent-tab-key") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "absent-tab-key", cx);
    let received = running.fixture.join("key-byte");
    tmux(
        &running,
        &[
            "send-keys",
            "-t",
            "alpha",
            &format!(
                "stty raw -echo; dd bs=1 count=1 of='{}' 2>/dev/null; stty sane",
                received.display()
            ),
            "Enter",
        ],
    );
    until(cx, "terminal waiting for one byte", |_| {
        tmux(
            &running,
            &[
                "display-message",
                "-p",
                "-t",
                "alpha",
                "#{pane_current_command}",
            ],
        )
        .trim()
            == "dd"
    });
    cx.simulate_keystrokes("ctrl-2");
    cx.simulate_input("x");
    until(cx, "ordinary input reaches terminal", |_| {
        std::fs::read(&received).is_ok_and(|b| b == b"x")
    });
    until(cx, "shell restored", |_| {
        tmux(
            &running,
            &[
                "display-message",
                "-p",
                "-t",
                "alpha",
                "#{pane_current_command}",
            ],
        )
        .trim()
            == "sh"
    });
    let raw = running.fixture.join("keys-off-byte");
    tmux(
        &running,
        &[
            "send-keys",
            "-t",
            "alpha",
            &format!(
                "stty raw -echo; dd bs=1 count=1 of='{}' 2>/dev/null; stty sane",
                raw.display()
            ),
            "Enter",
        ],
    );
    until(cx, "terminal waiting again", |_| {
        tmux(
            &running,
            &[
                "display-message",
                "-p",
                "-t",
                "alpha",
                "#{pane_current_command}",
            ],
        )
        .trim()
            == "dd"
    });
    keys_off(&shell, cx);
    cx.simulate_keystrokes("ctrl-2");
    until(cx, "keys off passes Ctrl+2 to the terminal", |_| {
        std::fs::read(&raw).is_ok_and(|b| b == [0])
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn search_shows_and_marks_a_wrapped_history_match(cx: &mut TestAppContext) {
    let Some(running) = start("search-marked-history") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "search-marked-history", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    tmux(
        &running,
        &[
            "send-keys",
            "-t",
            "alpha",
            "printf '%0300d\\n' 0; printf '%0300dmatch%s\\n' 0 'needle'",
            "Enter",
        ],
    );
    until(cx, "output reached the terminal", |cx| {
        shown(cx).contains("matchneedle")
    });
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    cx.simulate_keystrokes("ctrl-shift-f");
    until(cx, "search drawer opened over the windows", |cx| {
        cx.debug_bounds("find-drawer").is_some()
    });
    cx.simulate_input("matchneedle");
    until(cx, "search result", |cx| {
        cx.debug_bounds("find-match-0").is_some()
    });
    until_drawn(cx, &shell, DrawnAt::Panel("find"), &["alpha"]);
    click(cx, "find-match-0".into());
    until(cx, "matched line selected in the terminal", |cx| {
        page.read_with(cx, |p, _| {
            p.histories
                .get(&p.settings.workspace.focus)
                .is_some_and(|h| {
                    p.window_text(p.settings.workspace.focus)
                        .is_some_and(|text| text.contains("matchneedle"))
                        && h.screen
                            .lock()
                            .term
                            .selection_to_string()
                            .is_some_and(|text| text.contains("matchneedle"))
                })
        })
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A match whose pane ended says so and opens nothing, however the pane
/// ended, also once another session has its pane number and name, and in a
/// search closed and opened again (ahjo-p678). The matches of live panes
/// still open.
#[gpui::test]
fn a_match_of_an_ended_pane_says_so_and_opens_nothing(cx: &mut TestAppContext) {
    let Some(running) = start("search-ended") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "search-ended", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let print = |session: &str| {
        let say = format!("printf 'needle%s\\n' '-in-{session}'");
        tmux(&running, &["send-keys", "-t", session, &say, "Enter"]);
    };
    let ids = |session: &str| {
        let of = format!("={session}:");
        tmux(
            &running,
            &[
                "display-message",
                "-p",
                "-t",
                &of,
                "#{session_id} #{pane_id}",
            ],
        )
    };
    let listed = |cx: &mut VisualTestContext, names: &[&str]| {
        until(cx, &format!("exactly {names:?} listed"), |cx| {
            page.read_with(cx, |p, _| {
                p.fleet.all.len() == names.len()
                    && names
                        .iter()
                        .all(|n| p.fleet.all.iter().any(|s| s.name == *n))
            })
        });
    };
    // The row of `session`'s match, and whether it says it ended.
    let row = |cx: &mut VisualTestContext, session: &str| {
        page.read_with(cx, |p, _| {
            let (matches, _) = p.fleet.found()?;
            let i = matches
                .iter()
                .position(|m| m.of.as_ref().is_some_and(|of| of.name == session))?;
            Some((i, matches[i].ended))
        })
    };
    let opens_nothing = |cx: &mut VisualTestContext, session: &str| {
        let (i, ended) = row(cx, session).expect("its match is still listed");
        assert!(ended, "{session}'s match does not say it ended");
        let tag: &'static str = Box::leak(format!("find-ended-{i}").into_boxed_str());
        until(cx, "the row says it ended", |cx| {
            cx.debug_bounds(tag).is_some()
        });
        let windows = |cx: &mut VisualTestContext| {
            page.read_with(cx, |p, _| {
                let n = p.settings.workspace.windows().len();
                (0..n).map(|w| p.slot_key(w)).collect::<Vec<_>>()
            })
        };
        let before = windows(cx);
        click(cx, format!("find-match-{i}"));
        cx.run_until_parked();
        let said = shell.read_with(cx, |s, cx| {
            let status = s.hub().read(cx).frame.read(cx).status.clone();
            status.map(|s| s.text)
        });
        let why = format!("the pane of {session} it was in has ended");
        assert!(
            said.as_ref().is_some_and(|s| s.contains(&why)),
            "said {said:?}"
        );
        assert_eq!(windows(cx), before, "a window changed");
        page.read_with(cx, |p, _| assert!(p.histories.is_empty()));
    };
    let reopen = |cx: &mut VisualTestContext| {
        cx.simulate_keystrokes("escape");
        until(cx, "the search closed", |cx| {
            cx.debug_bounds("find-drawer").is_none()
        });
        cx.simulate_keystrokes("ctrl-shift-f");
        until(cx, "the search open again", |cx| {
            cx.debug_bounds("find-match-0").is_some()
        });
    };

    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    tmux(&running, &["new-session", "-d", "-s", "gamma"]);
    listed(cx, &["alpha", "beta", "gamma"]);
    for session in ["alpha", "beta", "gamma"] {
        print(session);
        let made = format!("needle-in-{session}");
        until(cx, "the words printed", |_| {
            tmux(&running, &["capture-pane", "-p", "-t", session]).contains(&made)
        });
    }
    cx.simulate_keystrokes("ctrl-shift-f");
    until(cx, "the search open", |cx| {
        cx.debug_bounds("find-drawer").is_some()
    });
    cx.simulate_input("needle-in");
    until(cx, "a match in each session", |cx| {
        ["alpha", "beta", "gamma"]
            .iter()
            .all(|s| row(cx, s).is_some())
    });

    // One ends by itself, one is killed: open search, then opened again.
    tmux(&running, &["send-keys", "-t", "beta", "exit", "Enter"]);
    listed(cx, &["alpha", "gamma"]);
    opens_nothing(cx, "beta");
    tmux(&running, &["kill-session", "-t", "gamma"]);
    listed(cx, &["alpha"]);
    opens_nothing(cx, "gamma");
    reopen(cx);
    opens_nothing(cx, "beta");
    opens_nothing(cx, "gamma");

    // A live one still opens at its line.
    let (i, ended) = row(cx, "alpha").unwrap();
    assert!(!ended, "alpha's match says it ended");
    click(cx, format!("find-match-{i}"));
    until(cx, "alpha's match selected in its window", |cx| {
        page.read_with(cx, |p, _| {
            p.histories.values().any(|h| {
                let text = h.screen.lock().term.selection_to_string();
                text.is_some_and(|t| t.contains("needle-in-alpha"))
            })
        })
    });
    cx.simulate_keystrokes("shift-end");
    page.update(cx, |p, cx| {
        p.histories.clear();
        cx.notify();
    });

    // tmux ends with its last session and counts from the start again: the
    // new alpha has the old one's session and pane numbers.
    let before = ids("alpha");
    tmux(&running, &["kill-session", "-t", "alpha"]);
    listed(cx, &[]);
    // While it ends it still takes connections, and answers none of them.
    until(cx, "the old tmux gone", |_| {
        std::os::unix::net::UnixStream::connect(&running.socket).is_err()
    });
    tmux(&running, &["new-session", "-d", "-s", "alpha"]);
    listed(cx, &["alpha"]);
    assert_eq!(ids("alpha"), before, "not the same numbers again");
    opens_nothing(cx, "alpha");
    reopen(cx);
    opens_nothing(cx, "alpha");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Reading back is live: what arrives goes on below the lines being read,
/// which stay where they are, and the input stays docked below them.
#[gpui::test]
fn typing_while_reading_history_reaches_the_program_and_keeps_the_history(cx: &mut TestAppContext) {
    let Some(running) = start("history-dock") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "history-dock", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.simulate_input("seq 1 300");
    cx.simulate_keystrokes("enter");
    // The last number on a line of its own: the typed command says 300 too,
    // and a history opened before the numbers fills in below its first line.
    until(cx, "output reached the terminal", |cx| {
        shown(cx).lines().any(|line| line == "300")
    });
    cx.simulate_keystrokes("shift-pageup");
    until(cx, "the history open, the input docked below it", |cx| {
        page.read_with(cx, |p, _| {
            p.histories.contains_key(&0) && p.geo.borrow()[0].dock.is_some()
        })
    });
    // The lines being read: the view's top, which the prompt being typed
    // on does not reach.
    let read = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| {
            let text = p.window_text(0).unwrap();
            text.lines().take(5).collect::<Vec<_>>().join("\n")
        })
    };
    let before = read(cx);
    cx.simulate_input("echo docked-$((6*7))");
    cx.simulate_keystrokes("enter");
    until(cx, "the program ran what was typed", |_| {
        tmux(&running, &["capture-pane", "-p", "-t", "alpha"]).contains("docked-42")
    });
    until(cx, "the output arrived below the history, live", |cx| {
        page.read_with(cx, |p, _| {
            p.histories
                .get(&0)
                .is_some_and(|h| h.screen.lock().text().contains("docked-42"))
        })
    });
    assert_eq!(read(cx), before, "the lines being read moved");
    cx.simulate_keystrokes("shift-end");
    until(cx, "back at the live screen", |cx| {
        page.read_with(cx, |p, _| p.histories.is_empty()) && shown(cx).contains("docked-42")
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// The link goes while a window waits for its history, which then never
/// comes: once the link is back the window opens one again (ahjo-krtm).
#[gpui::test]
fn a_history_lost_with_the_link_can_be_opened_again(cx: &mut TestAppContext) {
    let Some(running) = start("history-lost") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "history-lost", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.simulate_input("seq 1 300");
    cx.simulate_keystrokes("enter");
    until(cx, "output reached the terminal", |cx| {
        shown(cx).lines().any(|line| line == "300")
    });
    let node = ahjo_core::NodeId(running.node.clone());
    cx.update(|window, cx| {
        page.update(cx, |p, cx| {
            p.open_history(0, cx);
            assert_eq!(p.history_wanted.len(), 1, "one is awaited");
            p.link_changed(&node, Some(LinkState::Connecting), window, cx);
            assert!(p.history_wanted.is_empty(), "none can come any more");
            p.link_changed(&node, Some(LinkState::Open), window, cx);
            p.sync(cx);
        })
    });
    // The node lists its sessions on a new link; this one is the old.
    tmux(&running, &["new-session", "-d", "-s", "gamma"]);
    until(cx, "the sessions listed again", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "gamma"))
    });
    until(cx, "alpha's screen again", |cx| {
        shown(cx).lines().any(|line| line == "300")
    });
    cx.simulate_keystrokes("shift-pageup");
    until(cx, "the history open", |cx| {
        page.read_with(cx, |p, _| p.histories.contains_key(&0))
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A history opened while the window's program prints holds every line once,
/// also those printed between tmux's reading of it and its arrival, and the
/// lines being read stay where they are (ahjo-nsmw).
#[gpui::test]
fn a_history_opened_while_a_program_prints_holds_every_line_once(cx: &mut TestAppContext) {
    let Some(running) = start("history-streaming") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "history-streaming", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let folder = settings.parent().unwrap();
    for round in 0..4 {
        // It prints until told to stop, so it does all through the read
        // however slow the machine is, and pauses, so the window gets idle.
        let stop = folder.join(format!("stop-{round}"));
        let print = format!(
            "i=0; while [ ! -e '{}' ]; do i=$((i+1)); echo R{round}-$i-; [ $((i%10)) -ne 0 ] || sleep 0.1; done; echo R{round} ended",
            stop.display()
        );
        tmux(&running, &["send-keys", "-t", "alpha", &print, "Enter"]);
        let number = |line: &str| -> Option<usize> {
            let line = line.strip_prefix(&format!("R{round}-"))?;
            line.strip_suffix('-')?.parse().ok()
        };
        let last_on = |text: &str| text.lines().filter_map(number).next_back().unwrap_or(0);
        until(cx, "a screenful printed", |cx| last_on(&shown(cx)) > 100);
        let asked_at = last_on(&shown(cx));
        // The key asks for the history, and the window is busy until after it
        // has arrived, as lines go on coming.
        cx.update(|window, cx| {
            window.dispatch_keystroke(gpui::Keystroke::parse("shift-pageup").unwrap(), cx)
        });
        std::thread::sleep(Duration::from_millis(500));
        until(cx, "the history open", |cx| {
            page.read_with(cx, |p, _| p.histories.contains_key(&0))
        });
        let read = |cx: &mut VisualTestContext| {
            page.read_with(cx, |p, _| {
                let text = p.window_text(0).unwrap();
                text.lines().take(5).collect::<Vec<_>>().join("\n")
            })
        };
        let before = read(cx);
        // Every row there is, from the oldest line to the live screen's last.
        let rows = |cx: &mut VisualTestContext| {
            page.read_with(cx, |p, _| {
                let mut screen = p.histories[&0].screen.lock();
                screen.live_view();
                let last = screen.top();
                let mut rows = Vec::new();
                for top in 0..=last {
                    screen.view(top);
                    let text = screen.text();
                    let shown = if top == last { usize::MAX } else { 1 };
                    rows.extend(text.split('\n').take(shown).map(str::to_string));
                }
                screen.live_view();
                rows
            })
        };
        let live = |cx: &mut VisualTestContext| {
            page.read_with(cx, |p, _| p.histories[&0].screen.lock().text())
        };
        let opened_at = last_on(&live(cx));
        assert!(opened_at > asked_at, "nothing was printed during the read");
        until(cx, "more printed below", |cx| {
            last_on(&live(cx)) > opened_at + 60
        });
        std::fs::write(&stop, "").unwrap();
        let ended = format!("R{round} ended");
        until(cx, "the end arrived below", |cx| {
            live(cx).lines().any(|l| l == ended)
        });
        let last = last_on(&live(cx));
        let held: Vec<usize> = rows(cx).iter().filter_map(|row| number(row)).collect();
        let breaks: Vec<_> = held.windows(2).filter(|w| w[1] != w[0] + 1).collect();
        assert!(
            breaks.is_empty() && held.first() == Some(&1) && held.len() == last,
            "round {round}: {} of {last} lines, asked at {asked_at}, open at {opened_at}, not in order at {breaks:?}",
            held.len()
        );
        assert_eq!(read(cx), before, "the lines being read moved");
        cx.simulate_keystrokes("shift-end");
        until(cx, "back at the live screen", |cx| {
            page.read_with(cx, |p, _| p.histories.is_empty())
        });
    }
    let _ = std::fs::remove_dir_all(folder);
}

/// Send stands in the panel at the right of the windows, which make room
/// for it: it covers none of a lone window, and the window has its width
/// back once it closes.
#[gpui::test]
fn send_makes_room_beside_a_lone_window(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-layout") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-layout", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    let body = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| p.geo.borrow()[0].body);
    until(cx, "terminal geometry", |cx| body(cx).is_some());
    let whole = body(cx).unwrap().size.width;
    cx.simulate_keystrokes("ctrl-shift-enter");
    until(cx, "the window narrowed left of the drawer", |cx| {
        let Some(drawer) = cx.debug_bounds("send-drawer") else {
            return false;
        };
        body(cx)
            .is_some_and(|b| b.origin.x + b.size.width <= drawer.origin.x && b.size.width < whole)
    });
    assert!(!shown(cx).trim().is_empty());
    cx.simulate_keystrokes("escape");
    until(cx, "the window's width back", |cx| {
        cx.debug_bounds("send-drawer").is_none() && body(cx).is_some_and(|b| b.size.width == whole)
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// The Files panel stands at the right of the windows, which give it room.
/// Ctrl+B is never the app's: a focused terminal keeps it (tmux's prefix,
/// an agent's background key), so the panel stays, and so does it where
/// nothing takes the key; Ctrl+Shift+I puts it away and the window widens.
#[gpui::test]
fn the_files_panel_goes_and_comes_with_its_keys_and_ctrl_b_is_never_the_apps(
    cx: &mut TestAppContext,
) {
    let Some(running) = start("terminals-files-panel") else {
        return;
    };
    let (shell, cx, settings) = open_pages_with_alpha(
        &running,
        "files-panel",
        &[terminals, toy, ahjo_files_app::build],
        cx,
    );
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    let body = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| p.geo.borrow()[0].body);
    until(cx, "terminal geometry", |cx| body(cx).is_some());
    cx.simulate_keystrokes("ctrl-shift-i");
    until(cx, "the panel at the windows' right", |cx| {
        let Some(panel) = cx.debug_bounds("panel-right") else {
            return false;
        };
        body(cx).is_some_and(|b| b.origin.x + b.size.width <= panel.origin.x)
    });
    let beside = body(cx).unwrap().size.width;
    let window = cx.debug_bounds("window-0").expect("the window");
    cx.simulate_click(
        gpui::point(window.left() + px(20.), window.bottom() - px(20.)),
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert!(
        cx.update(|window, cx| page.read(cx).term_focus.is_focused(window)),
        "alpha's terminal has the keyboard"
    );
    cx.simulate_keystrokes("ctrl-b");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("panel-right").is_some(),
        "the terminal took Ctrl+B"
    );
    // The first press goes to the panel, the next hides it.
    cx.simulate_keystrokes("ctrl-shift-i");
    cx.run_until_parked();
    assert!(cx.debug_bounds("panel-right").is_some());
    assert!(
        !cx.update(|window, cx| page.read(cx).term_focus.is_focused(window)),
        "the panel has the keyboard"
    );
    cx.simulate_keystrokes("ctrl-shift-i");
    until(cx, "the panel gone and the window wider", |cx| {
        cx.debug_bounds("panel-right").is_none() && body(cx).is_some_and(|b| b.size.width > beside)
    });
    // Where nothing takes it, Ctrl+B is still not the app's.
    cx.update(|window, cx| {
        let focus = gpui::Focusable::focus_handle(shell.read(cx), cx);
        window.focus(&focus, cx);
    });
    cx.simulate_keystrokes("ctrl-b");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("panel-right").is_none(),
        "Ctrl+B left it put away"
    );
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// One message to several sessions, by the keyboard alone: each added on the
/// To line as in a mail, and sent to all with one Send; the drawer closes
/// once every one has it.
#[gpui::test]
fn send_goes_to_every_session_on_the_to_line(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-several") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "send-several", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    cx.update(|_, cx| {
        host.ask(
            Ask::Send {
                reference: "echo several-$((40+2))".into(),
                target: None,
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "the Send drawer", |cx| {
        cx.debug_bounds("send-go").is_some()
    });
    let aimed = |cx: &mut VisualTestContext| -> Vec<String> {
        page.read_with(cx, |p, _| {
            p.send.targets.iter().map(|k| k.name.clone()).collect()
        })
    };
    let line = |cx: &mut VisualTestContext| {
        let query = page.read_with(cx, |p, cx| p.send_finder.read(cx).query.clone());
        cx.update(|window, cx| {
            let query = query.read(cx);
            query.is_focused(window).then(|| query.text.clone())
        })
    };
    let listed = |cx: &mut VisualTestContext| cx.debug_bounds("send-offered").is_some();
    until(cx, "aimed at alpha", |cx| aimed(cx) == ["alpha"]);
    // The message has the keyboard and all the room; Tab goes to the line.
    assert!(line(cx).is_none() && !listed(cx));
    cx.simulate_keystrokes("tab");
    until(cx, "the sessions to add", |cx| listed(cx));
    cx.simulate_input("bta");
    cx.simulate_keystrokes("enter");
    assert_eq!(aimed(cx), ["alpha", "beta"]);
    assert_eq!(line(cx).as_deref(), Some(""), "ready for the next");
    // Words that find nothing add nobody, not a new agent either.
    cx.simulate_input("zzqqzz");
    cx.simulate_keystrokes("enter");
    assert_eq!(aimed(cx), ["alpha", "beta"]);
    assert_eq!(line(cx).as_deref(), Some("zzqqzz"), "the words stay");
    // Backspace edits the words first, then takes the last one off.
    cx.simulate_keystrokes("ctrl-a backspace");
    assert_eq!(aimed(cx), ["alpha", "beta"]);
    cx.simulate_keystrokes("backspace");
    assert_eq!(aimed(cx), ["alpha"]);
    cx.simulate_keystrokes("backspace");
    assert!(aimed(cx).is_empty());
    assert!(line(cx).is_some(), "it asks for one");
    cx.simulate_input("bta");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("alpha");
    cx.simulate_keystrokes("enter");
    // Escape is done with the line; Send stays, and so do words that are
    // nobody: nothing goes while they stand there.
    cx.simulate_input("bet");
    cx.simulate_keystrokes("escape");
    until(cx, "only the message", |cx| !listed(cx));
    until(cx, "both on the line", |cx| {
        cx.debug_bounds("send-aimed-beta,alpha").is_some()
    });
    let left = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, cx| p.send_finder.read(cx).words().to_string())
    };
    until(cx, "said to be nobody", |cx| {
        cx.debug_bounds("send-stray").is_some()
    });
    let sends = ["enter", "ctrl-enter"];
    for keys in sends {
        cx.simulate_keystrokes(keys);
        until(cx, "why nothing went", |cx| {
            cx.debug_bounds("send-strayed").is_some()
        });
        assert!(page.read_with(cx, |p, _| !is_sending(p)));
    }
    click(cx, "send-go".into());
    assert!(page.read_with(cx, |p, _| !is_sending(p)));
    assert_eq!(left(cx), "bet");
    click(cx, "send-drop-words".into());
    until(cx, "nothing said any more", |cx| {
        cx.debug_bounds("send-strayed").is_none() && cx.debug_bounds("send-stray").is_none()
    });
    assert!(aimed(cx) == ["beta", "alpha"] && left(cx).is_empty());
    // A session's whole name adds it as the line is left.
    cx.simulate_keystrokes("tab backspace backspace");
    cx.simulate_input("beta");
    cx.simulate_keystrokes("escape");
    until(cx, "beta added by its name", |cx| aimed(cx) == ["beta"]);
    assert_eq!(left(cx), "");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("alpha");
    cx.simulate_keystrokes("enter escape");
    // Enter on the line with nothing typed goes on to the message too.
    cx.simulate_keystrokes("tab enter");
    assert!(line(cx).is_none(), "the message has the keyboard");
    cx.simulate_keystrokes("enter");
    for session in ["alpha", "beta"] {
        until(cx, &format!("{session} ran it"), |_| {
            tmux(&running, &["capture-pane", "-p", "-t", session])
                .lines()
                .any(|l| l.trim() == "several-42")
        });
    }
    until(cx, "the drawer closed", |cx| {
        cx.debug_bounds("send-drawer").is_none()
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A tab rename open over Peek keeps what was typed when Send to session
/// in Peek closes both, as it would on blur (ahjo-dee); Esc still drops it.
#[gpui::test]
fn a_tab_rename_over_peek_is_kept_when_peek_closes_for_send(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-rename-peek") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "rename-peek", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let row = format!("row-{}::beta", running.node);
    let leaked: &'static str = Box::leak(row.clone().into_boxed_str());
    until(cx, "beta in the rail", |cx| {
        cx.debug_bounds(leaked).is_some()
    });
    let rename = |cx: &mut VisualTestContext, typed: &str| {
        click(cx, row.clone());
        until(cx, "the peek", |cx| cx.debug_bounds("peek-send").is_some());
        let act = page.read_with(cx, |p, _| {
            p.tab_menu(0)
                .into_iter()
                .find(|r| r.label == "Rename tab")
                .unwrap()
                .run
                .unwrap()
        });
        cx.update(|window, cx| act(window, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input(typed);
    };
    let name = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| p.settings.workspace.tabs[0].name.clone())
    };
    // Esc closes the rename first, keeping the old name.
    rename(cx, "Dropped");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(name(cx), None, "Esc keeps the old name");
    click(cx, "peek-send".into());
    until(cx, "peek closed", |cx| {
        cx.debug_bounds("peek-send").is_none()
    });
    assert_eq!(name(cx), None);
    // Send to session with the rename open over Peek keeps what was typed.
    rename(cx, "Ops");
    click(cx, "peek-send".into());
    until(cx, "peek closed", |cx| {
        cx.debug_bounds("peek-send").is_none()
    });
    assert_eq!(name(cx).as_deref(), Some("Ops"), "the typed name is kept");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Send asked from what shows in the panel (the Brain, a file) opens over
/// it, and gives it the keyboard back when it closes, sent or not, not to
/// the terminal (ahjo-4y1); Escape closes Send alone, and at the view it
/// hides the panel and gives the terminal the keyboard.
#[gpui::test]
fn send_from_the_panel_gives_the_keyboard_back_to_what_it_opened_over(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-beside") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "send-beside", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let toy = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    let note = cx.update(|_, cx| cx.new(|cx| Note(cx.focus_handle())));
    cx.update(|_, cx| toy.show_panel(Panel::new("note", note.clone()), cx));
    cx.run_until_parked();
    let note_focused =
        |cx: &mut VisualTestContext| cx.update(|window, cx| note.read(cx).0.is_focused(window));
    let ask = |cx: &mut VisualTestContext, reference: &str| {
        cx.update(|window, cx| window.focus(&note.read(cx).0.clone(), cx));
        cx.run_until_parked();
        assert!(note_focused(cx), "the view beside has the keyboard");
        cx.update(|_, cx| {
            toy.ask(
                Ask::Send {
                    reference: reference.into(),
                    target: None,
                },
                cx,
            )
        })
        .unwrap();
        until(cx, "the Send drawer", |cx| {
            cx.debug_bounds("send-go").is_some()
        });
    };
    // Closed unsent.
    ask(cx, "echo beside-back");
    click(cx, "panel-under-close".into());
    until(cx, "Send closed", |cx| {
        cx.debug_bounds("send-drawer").is_none()
    });
    assert!(cx.debug_bounds("toy-note").is_some(), "the view back");
    assert!(
        note_focused(cx),
        "closing Send gives the view the keyboard back"
    );
    // Sent: the drawer closes once it arrived.
    ask(cx, "echo beside-$((40+2))");
    click(cx, "send-go".into());
    until(cx, "alpha ran it", |_| {
        tmux(&running, &["capture-pane", "-p", "-t", "alpha"])
            .lines()
            .any(|l| l.trim() == "beside-42")
    });
    until(cx, "the drawer closed", |cx| {
        cx.debug_bounds("send-drawer").is_none()
    });
    assert!(
        note_focused(cx),
        "a send gives the view beside the keyboard back"
    );
    // Escape closes Send alone; at the view it hides the panel and the
    // terminal takes the keyboard.
    ask(cx, "echo beside-esc");
    cx.simulate_keystrokes("escape");
    until(cx, "Send closed by Escape", |cx| {
        cx.debug_bounds("send-drawer").is_none()
    });
    assert!(note_focused(cx), "Escape gives the view the keyboard back");
    cx.simulate_keystrokes("escape");
    until(cx, "the panel away", |cx| {
        cx.debug_bounds("panel-right").is_none()
    });
    assert!(cx.update(|window, cx| page.read(cx).term_focus.is_focused(window)));
    // With the view gone, Send alone; Escape gives the terminal the keys.
    cx.update(|_, cx| toy.close_panel("note", cx));
    cx.run_until_parked();
    cx.update(|_, cx| {
        toy.ask(
            Ask::Send {
                reference: "echo after".into(),
                target: None,
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "the Send drawer", |cx| {
        cx.debug_bounds("send-go").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "the drawer closed", |cx| {
        cx.debug_bounds("send-drawer").is_none()
    });
    assert!(cx.update(|window, cx| page.read(cx).term_focus.is_focused(window)));
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A shell would run the line naming a session as a command, so it is left
/// out for one, said so, and Send anyway sends it all the same.
#[gpui::test]
fn send_anyway_gives_a_shell_the_line_naming_a_session(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-anyway") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-anyway", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    cx.simulate_keystrokes("ctrl-shift-enter");
    let beta = format!("send-target-{}::beta", running.node);
    until(cx, "Send opened", |cx| cx.debug_bounds("send-to").is_some());
    add_to_send(cx, beta);
    until(cx, "left out for the shell, with Send anyway", |cx| {
        cx.debug_bounds("send-anyway").is_some()
    });
    // The list is over it until the line is left.
    cx.simulate_keystrokes("escape");
    until(cx, "the list gone", |cx| {
        cx.debug_bounds("send-offered").is_none()
    });
    click(cx, "send-anyway".into());
    until(cx, "and the way back", |cx| {
        cx.debug_bounds("send-leave-out").is_some()
    });
    click(cx, "send-go".into());
    until(cx, "the shell got the line naming alpha", |_| {
        tmux(&running, &["capture-pane", "-p", "-t", "beta"]).contains("session alpha on ")
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// The keyboard reaches Send anyway and Leave it out: Tab from the message
/// goes to the sessions, so Alt+Enter is their key, from the message too.
#[gpui::test]
fn alt_enter_sends_anyway_from_the_message(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-anyway-key") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-anyway-key", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    cx.simulate_keystrokes("ctrl-shift-enter");
    let beta = format!("send-target-{}::beta", running.node);
    until(cx, "Send opened", |cx| cx.debug_bounds("send-to").is_some());
    add_to_send(cx, beta);
    cx.simulate_keystrokes("enter");
    until(cx, "left out for the shell", |cx| {
        cx.debug_bounds("send-anyway").is_some()
    });
    let typing = |cx: &mut VisualTestContext| {
        page.update_in(cx, |p, window, cx| {
            p.send_message.read(cx).is_focused(window)
        })
    };
    assert!(typing(cx), "the message has the keyboard");
    cx.simulate_keystrokes("alt-enter");
    until(cx, "sent anyway, with the way back", |cx| {
        cx.debug_bounds("send-leave-out").is_some()
    });
    cx.simulate_keystrokes("alt-enter");
    until(cx, "left out again", |cx| {
        cx.debug_bounds("send-anyway").is_some()
    });
    cx.simulate_keystrokes("alt-enter");
    until(cx, "and anyway once more", |cx| {
        cx.debug_bounds("send-leave-out").is_some()
    });
    assert!(typing(cx), "the keyboard stays in the message");
    cx.simulate_keystrokes("enter");
    until(cx, "the shell got the line naming alpha", |_| {
        tmux(&running, &["capture-pane", "-p", "-t", "beta"]).contains("session alpha on ")
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// However short or narrow the panel is made, and however many sessions are
/// on the To line, the buttons stay whole in it and the message keeps a line
/// to write on.
#[gpui::test]
fn sends_buttons_stay_in_view_in_the_least_panel(cx: &mut TestAppContext) {
    use ahjo_app_kit::theme::size;
    let Some(running) = start("terminals-send-least") else {
        return;
    };
    for i in 0..8 {
        let name = format!("a-rather-long-name-{i}");
        tmux(&running, &["new-session", "-d", "-s", &name]);
    }
    let (shell, cx, settings) = open_with_alpha(&running, "send-least", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "all listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.len() >= 10)
    });
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |h, cx| {
            h.set_size(false, cx, |settings| {
                settings.panel_width = size::PANEL_MIN;
                let heights = &mut settings.passing_heights;
                // Saved under the least, which it is drawn at all the same.
                heights.insert("sessions/send".into(), 0.);
            });
        })
    });
    // Under a tab, where its height is its own; alone it fills the panel.
    let toy = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    let note = cx.new(|cx| Note(cx.focus_handle()));
    cx.update(|_, cx| toy.show_panel(Panel::new("note", note), cx));
    until(cx, "a tab", |cx| cx.debug_bounds("toy-note").is_some());
    cx.simulate_keystrokes("ctrl-shift-enter");
    until(cx, "Send opened", |cx| cx.debug_bounds("send-to").is_some());
    cx.simulate_keystrokes("shift-tab");
    cx.simulate_input("rather");
    until(cx, "the way to add all", |cx| {
        cx.debug_bounds("send-target-mark-all").is_some()
    });
    click(cx, "send-target-mark-all".into());
    until(cx, "all on the line", |cx| {
        page.read_with(cx, |p, _| p.send.targets.len() == 9)
    });
    let in_view = |cx: &mut VisualTestContext, when: &str| {
        let drawer = ahjo_testkit::app::held_still(cx, "send-drawer");
        for name in ["send-acts", "send-go", "send-to"] {
            let b = cx.debug_bounds(name).expect(name);
            assert!(
                b.top() >= drawer.top()
                    && b.bottom() <= drawer.bottom()
                    && b.left() >= drawer.left()
                    && b.right() <= drawer.right(),
                "{when}: {name} {b:?} in {drawer:?}"
            );
        }
        let (to, acts) = (
            cx.debug_bounds("send-to").unwrap(),
            cx.debug_bounds("send-acts").unwrap(),
        );
        let least = px(20.);
        assert!(acts.top() - to.bottom() > least, "{when}: no room between");
        // One of those it goes to can be seen, the last while adding.
        let all = page.read_with(cx, |p, _| p.send.targets.clone());
        let one = match when {
            "adding" => all.last(),
            _ => all.first(),
        };
        let chip = format!("send-drop-{}", one.unwrap().text());
        let chip = cx.debug_bounds(Box::leak(chip.into_boxed_str())).unwrap();
        assert!(
            chip.top() >= to.top() && chip.bottom() <= to.bottom(),
            "{when}: no chip in view: {chip:?} in {to:?}"
        );
    };
    // The message itself, two lines of it, and its last line with the caret.
    let can_be_written = |cx: &mut VisualTestContext, when: &str| {
        let acts = ahjo_testkit::app::held_still(cx, "send-acts");
        let to = cx.debug_bounds("send-to").unwrap();
        let message = page.read_with(cx, |p, cx| p.send_message.read(cx).bounds());
        let message = message.expect("drawn");
        assert!(
            message.top() > to.bottom()
                && message.bottom() < acts.top()
                && message.size.height >= px(34.),
            "{when}: {message:?} between {to:?} and {acts:?}"
        );
    };
    in_view(cx, "adding");
    cx.simulate_keystrokes("enter");
    until(cx, "only the message", |cx| {
        cx.debug_bounds("send-offered").is_none()
    });
    in_view(cx, "writing");
    until(cx, "left out for the shells", |cx| {
        cx.debug_bounds("send-anyway").is_some()
    });
    cx.simulate_input("one\ntwo\nthree\nfour");
    can_be_written(cx, "with a note over it");
    let above = ahjo_testkit::app::held_still(cx, "send-above");
    let anyway = cx.debug_bounds("send-anyway").unwrap();
    assert!(
        anyway.top() >= above.top() && anyway.bottom() <= above.bottom() + px(2.),
        "the note is in view: {anyway:?} in {above:?}"
    );
    // Why nothing went takes its room from what stands over the message.
    cx.simulate_keystrokes("tab");
    cx.simulate_input("nobody");
    cx.simulate_keystrokes("escape enter");
    until(cx, "why nothing went", |cx| {
        cx.debug_bounds("send-strayed").is_some()
    });
    can_be_written(cx, "with why nothing went");
    assert!(
        cx.debug_bounds("toy-note").is_some(),
        "the tab stays over it"
    );
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A new agent takes the place of the sessions chosen, and gives it back: taken
/// off, they are there again, and its session, still launching, gets nothing.
#[gpui::test]
fn a_new_agent_taken_off_gives_the_chosen_sessions_back(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-new-agent") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-new-agent", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let beta = format!("row-{}::beta", running.node);
    let beta: &'static str = Box::leak(beta.into_boxed_str());
    until(cx, "beta listed", |cx| cx.debug_bounds(beta).is_some());
    cx.simulate_keystrokes("ctrl-shift-enter");
    until(cx, "Send opened", |cx| {
        cx.debug_bounds("send-aimed-alpha").is_some()
    });
    cx.simulate_input("for alpha alone");
    cx.simulate_keystrokes("tab");
    until(cx, "the sessions to add", |cx| {
        cx.debug_bounds("send-target-first").is_some()
    });
    let row = format!("send-target-{}::beta", running.node);
    let row = cx
        .debug_bounds(Box::leak(row.into_boxed_str()))
        .expect("beta offered");
    let first = cx.debug_bounds("send-target-first").unwrap();
    assert!(first.top() >= row.bottom(), "a new agent is the last row");
    click(cx, "send-target-first".into());
    until(cx, "the new agent alone", |cx| {
        cx.debug_bounds("send-aimed-new-agent").is_some()
    });
    let alpha = format!("send-drop-{}::alpha", running.node);
    let alpha: &'static str = Box::leak(alpha.into_boxed_str());
    assert!(cx.debug_bounds(alpha).is_none(), "it does not go to alpha");
    // As its launch is asked for, and as its session has yet to be listed.
    let launching = |cx: &mut VisualTestContext, is_answered: bool| {
        page.update(cx, |p, cx| {
            p.send.new_agent = true;
            p.send_launching(4242, cx);
            if is_answered {
                p.send_launched(&running.node, 4242, Some("$99"), cx);
            }
            cx.notify();
        });
        until(cx, "the new agent on the line", |cx| {
            cx.debug_bounds("send-aimed-new-agent").is_some()
        });
    };
    let goes_to = |cx: &mut VisualTestContext, names: &[&str]| {
        page.read_with(cx, |p, cx| {
            assert!(!is_sending(p));
            assert!(!p.send.new_agent);
            assert!(
                p.send
                    .targets
                    .iter()
                    .map(|k| k.name.as_str())
                    .eq(names.iter().copied())
            );
            assert_eq!(p.send_message.read(cx).text, "for alpha alone");
        });
    };
    for is_answered in [false, true] {
        launching(cx, is_answered);
        click(cx, "send-drop-new-agent".into());
        until(cx, "alpha back", |cx| {
            cx.debug_bounds("send-aimed-alpha").is_some()
        });
        goes_to(cx, &["alpha"]);
    }
    for is_answered in [false, true] {
        launching(cx, is_answered);
        add_to_send(cx, format!("send-target-{}::beta", running.node));
        until(cx, "beta beside alpha", |cx| {
            cx.debug_bounds("send-aimed-alpha,beta").is_some()
        });
        goes_to(cx, &["alpha", "beta"]);
        click(cx, format!("send-drop-{}::beta", running.node));
        cx.simulate_keystrokes("escape");
        until(cx, "the list gone", |cx| {
            cx.debug_bounds("send-offered").is_none()
        });
    }
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A new agent taken off while it launches starts without the message, and the
/// keyboard stays in the message: what is typed on is not for a terminal.
#[gpui::test]
fn a_launch_taken_off_the_to_line_leaves_the_message_alone(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-launch-off") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-launch-off", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.simulate_keystrokes("ctrl-shift-enter");
    until(cx, "Send opened", |cx| {
        cx.debug_bounds("send-aimed-alpha").is_some()
    });
    cx.simulate_input("for alpha");
    let launch: &'static str = Box::leak(format!("launch-{MAX_WINDOWS}").into_boxed_str());
    add_to_send(cx, "send-target-first".into());
    until(cx, "the launcher", |cx| cx.debug_bounds(launch).is_some());
    scroll_to_launch(cx, "send-above");
    let sessions = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| p.fleet.all.len());
    let before = sessions(cx);
    // The session is listed no sooner than its launch is answered, and that
    // is heard only between two looks at the app.
    let at = ahjo_testkit::app::held_still(cx, launch).center();
    cx.simulate_mouse_down(at, gpui::MouseButton::Left, Modifiers::none());
    page.update(cx, |p, _| assert!(!is_sending(p)));
    cx.update(|window, cx| {
        let up = gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count: 1,
        };
        window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
        page.update(cx, |p, cx| {
            assert!(is_sending(p), "launching");
            p.send_drop_new_agent(window, cx);
        });
    });
    until(cx, "the new session", |cx| sessions(cx) > before);
    cx.run_until_parked();
    cx.simulate_input(" alone");
    page.read_with(cx, |p, cx| {
        assert_eq!(p.send_message.read(cx).text, "for alpha alone");
        assert!(p.send.targets.iter().map(|k| k.name.as_str()).eq(["alpha"]));
        assert!(!is_sending(p));
    });
    let names = tmux(&running, &["list-sessions", "-F", "#{session_name}"]);
    for name in names.lines() {
        let screen = tmux(&running, &["capture-pane", "-p", "-t", name]);
        assert!(!screen.contains("for alpha"), "{name} got it: {screen}");
    }
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Send as its user finds it: whom it goes to, and what is written in it.
fn send_shows(cx: &mut VisualTestContext, aimed: &str, message: &str) -> bool {
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let aimed: &'static str = Box::leak(format!("send-aimed-{aimed}").into_boxed_str());
    let text = page.read_with(cx, |p, cx| p.send_message.read(cx).text.clone());
    cx.debug_bounds(aimed).is_some() && text == message
}

fn open_send_for(running: &Running, name: &str, cx: &mut VisualTestContext) {
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let key = Key {
        node: running.node.clone(),
        user: String::new(),
        name: name.into(),
    };
    cx.update(|window, cx| page.update(cx, |p, cx| p.open_send(key, window, cx)));
    cx.run_until_parked();
}

/// The link goes before the node says what became of a send, and comes back.
fn lose_link(running: &Running, cx: &mut VisualTestContext) {
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let node = ahjo_core::NodeId(running.node.clone());
    for state in [LinkState::Connecting, LinkState::Open] {
        cx.update(|window, cx| {
            page.update(cx, |p, cx| p.link_changed(&node, Some(state), window, cx))
        });
    }
}

/// Send says that the message may have arrived already.
fn doubts(cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds("send-again").is_some()
}

fn sends_no_more(cx: &mut VisualTestContext) -> bool {
    cx.debug_bounds("status").is_some() && cx.debug_bounds("send-drawer").is_none()
}

fn sends(cx: &mut VisualTestContext) -> bool {
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    page.read_with(cx, |p, _| is_sending(p))
}

/// What is in Send is sent, and the link goes before the node's answer.
fn send_in_vain(running: &Running, cx: &mut VisualTestContext) {
    let hangs = hang(running);
    cx.simulate_keystrokes("enter");
    assert!(sends(cx));
    lose_link(running, cx);
    drop(hangs);
    until(cx, "it is given back", |cx| !sends(cx));
    settle(cx);
}

fn is_sending(p: &Terminals) -> bool {
    p.send_going.is_some()
}

fn is_pasted(p: &Terminals) -> bool {
    p.send_going.as_ref().is_some_and(|g| g.is_pasted())
}

fn send_has_keyboard(cx: &mut VisualTestContext) -> bool {
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.update(|window, cx| page.read(cx).send_message.read(cx).is_focused(window))
}

fn screen_of(running: &Running, session: &str) -> String {
    tmux(running, &["capture-pane", "-p", "-t", session])
}

fn ran(running: &Running, session: &str, line: &str) -> usize {
    let screen = screen_of(running, session);
    screen.lines().filter(|l| l.trim() == line).count()
}

fn beta_listed(cx: &mut VisualTestContext) {
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
}

/// What the user writes while a message is on its way is the next one: it
/// stays where they write it, the keyboard with it, whatever becomes of the
/// first.
#[gpui::test]
fn what_is_written_during_a_send_is_the_next_message(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-typing") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "send-typing", cx);
    cx.update(|window, _| window.activate_window());
    beta_listed(cx);
    open_send_for(&running, "alpha", cx);
    cx.simulate_input("echo first-$((40+2))");
    let hangs = hang(&running);
    cx.simulate_keystrokes("enter");
    cx.simulate_input("echo next");
    // Nor does it go before the first has arrived.
    cx.simulate_keystrokes("enter");
    until(cx, "that it is not sent", |cx| {
        cx.debug_bounds("status").is_some()
    });
    drop(hangs);
    until(cx, "the first arrived", |_| {
        ran(&running, "alpha", "first-42") == 1
    });
    settle(cx);
    let frame = shell.read_with(cx, |s, cx| s.hub().read(cx).frame.clone());
    let said = frame.read_with(cx, |f, _| f.status.as_ref().map(|said| said.text.clone()));
    let said = said.expect("how the first went");
    assert!(said.contains("Sent to alpha") && said.contains("is not sent yet"));
    cx.simulate_input("-$((40+3))");
    assert!(send_shows(cx, "alpha", "echo next-$((40+3))"));
    assert!(send_has_keyboard(cx));
    cx.simulate_keystrokes("enter");
    until(cx, "the next arrived", |_| {
        ran(&running, "alpha", "next-43") == 1
    });
    until(cx, "Send closed", sends_no_more);

    // One that fails does not join it, and waits for the user.
    open_send_for(&running, "alpha", cx);
    cx.simulate_input("echo lost-$((40+2))");
    let hangs = hang(&running);
    cx.simulate_keystrokes("enter");
    cx.simulate_input("echo after");
    lose_link(&running, cx);
    until(cx, "the lost one waits", |cx| {
        cx.debug_bounds("send-more").is_some()
    });
    drop(hangs);
    cx.simulate_input("-$((40+4))");
    assert!(send_shows(cx, "alpha", "echo after-$((40+4))") && !doubts(cx));
    assert!(send_has_keyboard(cx));
    cx.simulate_keystrokes("enter");
    until(cx, "it arrived", |_| {
        ran(&running, "alpha", "after-44") == 1
    });
    until(cx, "the answer", |cx| !sends(cx));
    assert!(send_shows(cx, "alpha", "") && send_has_keyboard(cx));
    click(cx, "send-show-0".into());
    assert!(send_shows(cx, "alpha", "echo lost-$((40+2))") && doubts(cx));
    click(cx, "send-again".into());
    until(cx, "Send closed", sends_no_more);

    // Written and taken back is gone on with all the same.
    open_send_for(&running, "alpha", cx);
    cx.simulate_input("echo last-$((40+2))");
    let hangs = hang(&running);
    cx.simulate_keystrokes("enter x backspace");
    drop(hangs);
    until(cx, "it arrived", |cx| !sends(cx));
    settle(cx);
    assert!(send_shows(cx, "alpha", "") && send_has_keyboard(cx));
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Time for an answer that should change nothing.
fn settle(cx: &mut VisualTestContext) {
    let end = Instant::now() + Duration::from_secs(1);
    while Instant::now() < end {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Opened for another session while a message is on its way, Send is that
/// one's at once: what is written there goes there and nowhere else, and the
/// answer to the first turns nothing under the user's hands.
#[gpui::test]
fn send_opens_for_another_during_a_send(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-next") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "send-next", cx);
    cx.update(|window, _| window.activate_window());
    beta_listed(cx);
    let toy = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("toy", &[]));
    open_send_for(&running, "alpha", cx);
    cx.simulate_input("echo one-$((40+2))");
    let hangs = hang(&running);
    cx.simulate_keystrokes("enter");
    open_send_for(&running, "beta", cx);
    cx.simulate_input("echo do not ");
    drop(hangs);
    until(cx, "alpha ran it", |_| {
        ran(&running, "alpha", "one-42") == 1
    });
    settle(cx);
    cx.simulate_input("delete it");
    assert!(send_shows(cx, "beta", "echo do not delete it"));
    assert!(send_has_keyboard(cx));
    cx.simulate_keystrokes("enter");
    until(cx, "beta ran it whole", |_| {
        ran(&running, "beta", "do not delete it") == 1
    });
    until(cx, "Send closed", sends_no_more);

    // Put away and opened again for the first session, it stays that one's.
    open_send_for(&running, "alpha", cx);
    cx.simulate_input("echo two-$((40+2))");
    let hangs = hang(&running);
    cx.simulate_keystrokes("enter");
    open_send_for(&running, "beta", cx);
    cx.simulate_keystrokes("escape");
    until(cx, "Send put away", sends_no_more);
    open_send_for(&running, "alpha", cx);
    cx.simulate_input("for alpha");
    drop(hangs);
    until(cx, "alpha ran it", |_| {
        ran(&running, "alpha", "two-42") == 1
    });
    settle(cx);
    cx.simulate_input(" alone");
    assert!(send_shows(cx, "alpha", "for alpha alone") && send_has_keyboard(cx));

    // Handed something by another page, it shows that at once as well.
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("echo three-$((40+2))");
    let hangs = hang(&running);
    cx.simulate_keystrokes("enter");
    let ask = Ask::Send {
        reference: "handed over".into(),
        target: None,
    };
    cx.update(|_, cx| toy.ask(ask, cx)).unwrap();
    cx.run_until_parked();
    cx.simulate_input("look");
    drop(hangs);
    until(cx, "alpha ran it", |_| {
        ran(&running, "alpha", "three-42") == 1
    });
    settle(cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    page.read_with(cx, |p, cx| {
        assert_eq!(p.send.reference.as_deref(), Some("handed over"));
        assert_eq!(p.send_message.read(cx).text, "look");
    });
    assert!(!screen_of(&running, "alpha").contains("look"));
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A message that reached one session and not another is not offered to the
/// first again: it is the other's.
#[gpui::test]
fn a_session_the_message_reached_is_not_offered_it_again(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-reached") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-reached", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    for (n, since) in ["", "echo since"].into_iter().enumerate() {
        open_send_for(&running, "alpha", cx);
        let words = format!("echo reached{n}-$((40+2))");
        cx.simulate_input(&words);
        page.update(cx, |p, cx| {
            let gone = Key {
                name: "gone".into(),
                ..p.send.targets[0].clone()
            };
            p.send.targets.push(gone);
            cx.notify();
        });
        let hangs = hang(&running);
        cx.simulate_keystrokes("enter");
        cx.simulate_input(since);
        drop(hangs);
        until(cx, "alpha ran it", |_| {
            ran(&running, "alpha", &format!("reached{n}-42")) == 1
        });
        settle(cx);
        assert!(send_shows(cx, "alpha,gone", since));
        open_send_for(&running, "alpha", cx);
        assert!(send_shows(cx, "alpha", since));
        click(cx, "send-show-0".into());
        assert!(send_shows(cx, "gone", &words) && !doubts(cx));
        open_send_for(&running, "alpha", cx);
        // What was written since waits after it.
        click(cx, "send-throw-0".into());
        if n == 1 {
            click(cx, "send-throw-1".into());
        }
        cx.simulate_keystrokes("ctrl-a backspace escape");
        until(cx, "Send closed", sends_no_more);
        open_send_for(&running, "alpha", cx);
        assert!(cx.debug_bounds("send-more").is_none(), "thrown away");
    }
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A message that may have arrived is not sent there again unless the user
/// says so, however often Send was closed and opened, for that session or
/// another, since. Nor does it take the place of what is written for another.
#[gpui::test]
fn what_may_have_arrived_is_remembered_with_its_draft(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-doubt") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-doubt", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    let count = || {
        let screen = tmux(&running, &["capture-pane", "-p", "-t", "alpha"]);
        screen.lines().filter(|l| l.trim() == "once-42").count()
    };
    let words = "echo once-$((40+2))";
    open_send_for(&running, "alpha", cx);
    cx.simulate_input(words);
    let hangs = hang(&running);
    cx.simulate_keystrokes("enter");
    open_send_for(&running, "beta", cx);
    cx.simulate_input("for beta");
    lose_link(&running, cx);
    until(cx, "alpha's waits", |cx| {
        cx.debug_bounds("send-more").is_some()
    });
    assert!(send_shows(cx, "beta", "for beta") && !doubts(cx));
    drop(hangs);
    until(cx, "it did arrive", |_| count() == 1);

    // Another for the same session is no doubt's.
    open_send_for(&running, "alpha", cx);
    assert!(!doubts(cx) && send_shows(cx, "alpha", ""));
    click(cx, "send-show-0".into());
    assert!(doubts(cx) && send_shows(cx, "alpha", words), "shown");
    open_send_for(&running, "beta", cx);
    assert!(!doubts(cx) && send_shows(cx, "beta", "for beta"));
    click(cx, "send-show-0".into());
    assert!(doubts(cx) && send_shows(cx, "alpha", words), "back at it");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(send_shows(cx, "alpha", words), "nothing went");

    // Sent again in vain, it may be there from before all the same.
    let node = ahjo_core::NodeId(running.node.clone());
    let link = |state: LinkState, cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            page.update(cx, |p, cx| p.link_changed(&node, Some(state), window, cx))
        });
    };
    link(LinkState::Connecting, cx);
    click(cx, "send-again".into());
    page.read_with(cx, |p, _| assert!(p.send.missed[0].why.contains("is away")));
    until(cx, "it still may be there", doubts);
    link(LinkState::Open, cx);
    click(cx, "send-again".into());
    until(cx, "alpha ran it again", |_| count() == 2);
    // Beta's, put aside for it, waits there.
    until(cx, "the answer", |cx| !sends(cx));
    assert!(cx.debug_bounds("send-show-0").is_some());
    open_send_for(&running, "alpha", cx);
    assert!(!doubts(cx) && send_shows(cx, "alpha", ""));
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A new agent asked for while the message is on its way to others is not
/// launched before theirs has arrived. Its own goes to it also when Send is
/// opened for another session before it runs, and leaves that one's alone.
#[gpui::test]
fn a_new_agent_waits_for_the_send_under_way(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-launch-wait") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-launch-wait", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let sessions = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| p.fleet.all.len());
    let before = sessions(cx);
    open_send_for(&running, "alpha", cx);
    cx.simulate_input("echo both");
    let hangs = hang(&running);
    cx.simulate_keystrokes("enter");
    let launch: &'static str = Box::leak(format!("launch-{MAX_WINDOWS}").into_boxed_str());
    add_to_send(cx, "send-target-first".into());
    until(cx, "the launcher", |cx| cx.debug_bounds(launch).is_some());
    scroll_to_launch(cx, "send-above");
    click(cx, launch.into());
    until(cx, "why it does not", |cx| {
        cx.debug_bounds("status").is_some()
    });
    drop(hangs);
    until(cx, "alpha has it", |_| {
        tmux(&running, &["capture-pane", "-p", "-t", "alpha"])
            .lines()
            .any(|l| l.trim() == "both")
    });
    until(cx, "the answer", |cx| {
        !page.read_with(cx, |p, _| is_sending(p))
    });
    assert!(send_shows(cx, "new-agent", ""));
    click(cx, "send-message".into());
    cx.simulate_input("echo newcomer");
    assert_eq!(sessions(cx), before, "none was launched");
    scroll_to_launch(cx, "send-above");
    click(cx, launch.into());
    open_send_for(&running, "beta", cx);
    cx.simulate_input("for beta");
    until(cx, "the new session", |cx| sessions(cx) > before);
    until(cx, "it got the message", |_| {
        let all = tmux(&running, &["list-sessions", "-F", "#{session_name}"]);
        let mut new = all.lines().filter(|s| !["alpha", "beta"].contains(s));
        new.any(|s| screen_of(&running, s).contains("echo newcomer"))
    });
    settle(cx);
    assert!(send_shows(cx, "beta", "for beta") && send_has_keyboard(cx));
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Messages that failed wait one by one, each with all its sessions, and
/// nothing shows them but the user: what is typed on after another has arrived
/// is the next message where the user was writing.
#[gpui::test]
fn failed_messages_wait_whole_until_the_user_shows_them(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-failed") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-failed", cx);
    cx.simulate_resize(gpui::size(px(1440.), px(1200.)));
    cx.update(|window, _| window.activate_window());
    beta_listed(cx);
    // Another tab holds the panel open, whatever Send does.
    cx.simulate_keystrokes("ctrl-shift-f");
    open_send_for(&running, "alpha", cx);
    cx.simulate_input("echo both");
    add_to_send(cx, format!("send-target-{}::beta", running.node));
    cx.simulate_keystrokes("escape");
    click(cx, "send-message".into());
    send_in_vain(&running, cx);
    open_send_for(&running, "alpha", cx);
    assert!(send_shows(cx, "alpha", ""), "it does not come by itself");
    cx.simulate_input("echo second");
    send_in_vain(&running, cx);
    open_send_for(&running, "alpha", cx);
    assert!(send_shows(cx, "alpha", ""), "nor does either");

    open_send_for(&running, "beta", cx);
    cx.simulate_input("echo third-$((40+2))");
    cx.simulate_keystrokes("enter");
    until(cx, "beta ran it", |_| {
        ran(&running, "beta", "third-42") == 1
    });
    until(cx, "the answer", |cx| !sends(cx));
    settle(cx);
    cx.simulate_input("echo next");
    assert!(send_shows(cx, "beta", "echo next") && send_has_keyboard(cx));

    click(cx, "send-show-0".into());
    assert!(send_shows(cx, "alpha,beta", "echo both") && doubts(cx));
    click(cx, "send-show-0".into());
    assert!(send_shows(cx, "alpha", "echo second") && doubts(cx));
    click(cx, "send-show-0".into());
    assert!(send_shows(cx, "beta", "echo next") && !doubts(cx));
    click(cx, "send-throw-1".into());
    click(cx, "send-show-0".into());
    assert!(send_shows(cx, "alpha,beta", "echo both"), "the other went");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A message thrown away stays where it was listed until Send closes, to be
/// had back: a second press in the same place, however late, throws away no
/// other.
#[gpui::test]
fn a_discarded_message_can_be_had_back(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-discard") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-discard", cx);
    cx.update(|window, _| window.activate_window());
    for words in ["echo one", "echo two"] {
        open_send_for(&running, "alpha", cx);
        cx.simulate_input(words);
        send_in_vain(&running, cx);
    }
    open_send_for(&running, "alpha", cx);
    let at = cx.debug_bounds("send-throw-0").unwrap().center();
    for _ in 0..2 {
        cx.simulate_click(at, Modifiers::none());
        cx.run_until_parked();
    }
    assert!(cx.debug_bounds("send-show-0").is_none());
    assert!(cx.debug_bounds("send-show-1").is_some(), "the other stays");
    click(cx, "send-undo-0".into());
    click(cx, "send-show-0".into());
    assert!(send_shows(cx, "alpha", "echo one") && doubts(cx));
    click(cx, "send-throw-0".into());
    cx.simulate_keystrokes("escape");
    until(cx, "Send closed", sends_no_more);
    open_send_for(&running, "alpha", cx);
    click(cx, "send-show-0".into());
    assert!(send_shows(cx, "alpha", "echo one"));
    assert!(cx.debug_bounds("send-more").is_none(), "the other is gone");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// While Send is closed with a message waiting in it the panel's name says
/// so, open or hidden, and a press there shows Send.
#[gpui::test]
fn the_panel_says_what_waits_in_send(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-dot") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-dot", cx);
    cx.update(|window, _| window.activate_window());
    let drawn = |cx: &mut VisualTestContext, name: &'static str| cx.debug_bounds(name).is_some();
    open_send_for(&running, "alpha", cx);
    cx.simulate_input("echo late");
    send_in_vain(&running, cx);
    assert!(drawn(cx, "send-show-0") && !drawn(cx, "panel-news-0"));
    for is_hidden in [true, false] {
        if !is_hidden {
            cx.simulate_keystrokes("ctrl-shift-f");
        }
        open_send_for(&running, "alpha", cx);
        cx.simulate_keystrokes("escape");
        until(cx, "Send closed", |cx| !drawn(cx, "send-drawer"));
        assert_eq!(drawn(cx, "panel-right"), !is_hidden);
        assert!(drawn(cx, "panel-news-0"));
        click(cx, "panel-name-0".into());
        until(cx, "Send again", |cx| drawn(cx, "send-show-0"));
        assert!(!drawn(cx, "panel-news-0"));
        click(cx, "panel-name-0".into());
        until(cx, "the panel away", |cx| !drawn(cx, "panel-right"));
        assert!(drawn(cx, "panel-news-0"));
    }
    // Shown and closed again it is there as it was, until it is thrown away.
    click(cx, "panel-name-0".into());
    click(cx, "send-show-0".into());
    cx.simulate_keystrokes("escape");
    until(cx, "Send closed", |cx| !drawn(cx, "send-drawer"));
    click(cx, "panel-name-0".into());
    until(cx, "it in Send", |cx| {
        send_shows(cx, "alpha", "echo late") && doubts(cx)
    });
    // The list of sessions does not come over it under the press.
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.update(|window, cx| {
        page.update(cx, |p, cx| p.open_send_with(None, None, window, cx));
        window.blur(cx);
    });
    click(cx, "send-throw-0".into());
    until(cx, "it thrown away", |cx| drawn(cx, "send-undo-0"));
    cx.update(|window, cx| window.focus(&page.read(cx).send_message.focus_handle(cx), cx));
    cx.simulate_keystrokes("escape");
    until(cx, "Send closed", |cx| !drawn(cx, "send-drawer"));
    assert!(!drawn(cx, "panel-news-0"));
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A message that fails with Send closed waits in the panel, whose name says
/// so, for all it was sent to. So does one that is only what was handed over,
/// also once Send was opened for another session.
#[gpui::test]
fn what_fails_with_send_closed_waits_in_the_panel(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-closed") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-closed", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    beta_listed(cx);
    let alpha = page.read_with(cx, |p, _| {
        let alpha = p.fleet.all.iter().find(|s| s.name == "alpha");
        Key::of(alpha.unwrap())
    });
    let reference = Some("handed over".to_string());
    cx.update(|window, cx| {
        page.update(cx, |p, cx| {
            p.open_send_with(reference, Some(alpha), window, cx)
        })
    });
    add_to_send(cx, format!("send-target-{}::beta", running.node));
    cx.simulate_keystrokes("escape");
    click(cx, "send-message".into());
    let hangs = hang(&running);
    cx.simulate_keystrokes("enter");
    cx.simulate_keystrokes("escape");
    until(cx, "Send closed", |cx| {
        cx.debug_bounds("send-drawer").is_none()
    });
    lose_link(&running, cx);
    drop(hangs);
    until(cx, "the panel's mark", |cx| {
        cx.debug_bounds("panel-news-0").is_some()
    });
    click(cx, "panel-name-0".into());
    let is_whole = |cx: &mut VisualTestContext| {
        let reference = page.read_with(cx, |p, _| p.send.reference.clone());
        send_shows(cx, "alpha,beta", "")
            && doubts(cx)
            && reference.as_deref() == Some("handed over")
    };
    until(cx, "it in Send", is_whole);
    open_send_for(&running, "beta", cx);
    assert!(send_shows(cx, "beta", "") && !doubts(cx));
    click(cx, "send-show-0".into());
    assert!(is_whole(cx));
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A new agent is on the To line again when Send is opened again where it was
/// launched, to be taken off. One whose session never shows gives the message
/// back in time, and others can be sent.
#[gpui::test]
fn a_launch_that_comes_to_nothing_gives_its_message_back(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-unlisted") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-unlisted", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    beta_listed(cx);
    open_send_for(&running, "alpha", cx);
    cx.simulate_input("for the new one");
    let launch = |cx: &mut VisualTestContext| {
        page.update(cx, |p, cx| {
            p.send.new_agent = true;
            p.send_launching(4242, cx);
            p.send_launched(&running.node, 4242, Some("$99"), cx);
        });
        open_send_for(&running, "beta", cx);
        assert!(send_shows(cx, "beta", "") && sends(cx));
    };
    launch(cx);
    open_send_for(&running, "alpha", cx);
    assert!(send_shows(cx, "new-agent", ""), "it is still launching");
    click(cx, "send-drop-new-agent".into());
    assert!(send_shows(cx, "alpha", "for the new one") && !sends(cx));

    launch(cx);
    cx.executor()
        .advance_clock(ahjo_terminals_contract::commands::LAUNCH_WAIT);
    until(cx, "it is given up", |cx| !sends(cx));
    cx.simulate_input("echo free-$((40+2))");
    assert!(send_shows(cx, "beta", "echo free-$((40+2))"));
    cx.simulate_keystrokes("enter");
    until(cx, "beta ran it", |_| ran(&running, "beta", "free-42") == 1);
    click(cx, "send-show-0".into());
    assert!(send_shows(cx, "new-agent", "for the new one"));

    // Where the user still is in that Send, the message does not come under
    // their hands either.
    for is_given_up in [true, false] {
        page.update(cx, |p, cx| {
            p.send_launching(4242, cx);
            p.send_launched(&running.node, 4242, Some("$99"), cx);
        });
        if is_given_up {
            cx.executor()
                .advance_clock(ahjo_terminals_contract::commands::LAUNCH_WAIT);
            until(cx, "it is given up", |cx| !sends(cx));
            assert!(send_shows(cx, "new-agent", ""));
        }
        click(cx, "send-message".into());
        cx.simulate_input("since");
        if !is_given_up {
            click(cx, "send-drop-new-agent".into());
            assert!(!sends(cx));
        }
        let text = page.read_with(cx, |p, cx| p.send_message.read(cx).text.clone());
        assert_eq!(text, "since");
        cx.simulate_keystrokes("ctrl-a backspace");
        click(cx, "send-show-0".into());
        assert!(send_shows(cx, "new-agent", "for the new one"));
    }
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Pastes a file into Send's message.
fn attach_to_send(running: &Running, cx: &mut VisualTestContext) {
    let file = running.fixture.join("attached.txt");
    std::fs::write(&file, "attached").unwrap();
    let item = gpui::ClipboardItem {
        entries: vec![gpui::ClipboardEntry::ExternalPaths(gpui::ExternalPaths(
            std::iter::once(file).collect(),
        ))],
    };
    cx.write_to_clipboard(item);
    click(cx, "send-message".into());
    cx.simulate_keystrokes("ctrl-v");
}

/// A message goes to the pane it was sent to, also when a session added while
/// its file is on its way ends that choice for the next send.
#[gpui::test]
fn a_send_keeps_the_pane_it_was_sent_to(cx: &mut TestAppContext) {
    let Some(running) = start_config("terminals-send-pane-kept", false, false, true, false) else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-pane-kept", cx);
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    cx.update(|window, _| window.activate_window());
    tmux(&running, &["split-window", "-d", "-t", "alpha"]);
    let panes = tmux(&running, &["list-panes", "-t", "alpha", "-F", "#{pane_id}"]);
    let panes: Vec<&str> = panes.lines().collect();
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    open_send_for(&running, "alpha", cx);
    until(cx, "its panes", |cx| {
        cx.debug_bounds("send-pane-1").is_some()
    });
    click(cx, "send-pane-1".into());
    attach_to_send(&running, cx);
    cx.simulate_input("echo to-the-pane");
    page.read_with(cx, |p, _| assert_eq!(p.send.files.len(), 1));
    let beta: &'static str =
        Box::leak(format!("send-target-{}::beta", running.node).into_boxed_str());
    cx.simulate_keystrokes("tab");
    until(cx, "beta offered", |cx| cx.debug_bounds(beta).is_some());
    let at = ahjo_testkit::app::held_still(cx, beta).center();
    cx.simulate_mouse_down(at, gpui::MouseButton::Left, Modifiers::none());
    // The node's answer is heard only between two looks at the app.
    cx.update(|window, cx| {
        page.update(cx, |p, cx| p.send_now(false, window, cx));
        let up = gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count: 1,
        };
        window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
    });
    page.read_with(cx, |p, _| {
        assert!(p.send.targets.len() == 2 && is_sending(p));
    });
    let has =
        |pane: &str| tmux(&running, &["capture-pane", "-p", "-t", pane]).contains("to-the-pane");
    until(cx, "either pane has it", |_| has(panes[0]) || has(panes[1]));
    assert!(has(panes[1]) && !has(panes[0]), "the one chosen");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// The pane chosen while the message's file is on its way is where it goes:
/// it is the one Send shows.
#[gpui::test]
fn a_pane_chosen_during_an_upload_gets_the_message(cx: &mut TestAppContext) {
    let Some(running) = start_config("terminals-send-pane-late", false, false, true, false) else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-pane-late", cx);
    cx.simulate_resize(gpui::size(px(1440.), px(900.)));
    cx.update(|window, _| window.activate_window());
    tmux(&running, &["split-window", "-d", "-t", "alpha"]);
    let panes = tmux(&running, &["list-panes", "-t", "alpha", "-F", "#{pane_id}"]);
    let panes: Vec<&str> = panes.lines().collect();
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    open_send_for(&running, "alpha", cx);
    until(cx, "its panes", |cx| {
        cx.debug_bounds("send-pane-1").is_some()
    });
    click(cx, "send-pane-1".into());
    attach_to_send(&running, cx);
    cx.simulate_input("echo to-the-pane");
    let at = ahjo_testkit::app::held_still(cx, "send-pane-0").center();
    cx.update(|window, cx| {
        page.update(cx, |p, cx| p.send_now(false, window, cx));
        press(at, window, cx);
        assert!(is_sending(page.read(cx)));
    });
    let has = |pane: &str| screen_of(&running, pane).contains("to-the-pane");
    until(cx, "either pane has it", |_| has(panes[0]) || has(panes[1]));
    assert!(has(panes[0]) && !has(panes[1]), "the one shown");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A press between two looks at the app, as the node's answer is heard only
/// there.
fn press(at: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut gpui::App) {
    let (button, modifiers) = (gpui::MouseButton::Left, Modifiers::none());
    let down = gpui::MouseDownEvent {
        button,
        position: at,
        modifiers,
        click_count: 1,
        first_mouse: false,
    };
    let up = gpui::MouseUpEvent {
        button,
        position: at,
        modifiers,
        click_count: 1,
    };
    window.dispatch_event(gpui::PlatformInput::MouseDown(down), cx);
    window.dispatch_event(gpui::PlatformInput::MouseUp(up), cx);
}

/// A session taken off while the message's file is on its way gets nothing,
/// and that the message may be there from before is not forgotten.
#[gpui::test]
fn a_session_taken_off_during_an_upload_keeps_its_doubt(cx: &mut TestAppContext) {
    let Some(running) = start_config("terminals-send-gap", false, false, true, false) else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-gap", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    open_send_for(&running, "alpha", cx);
    attach_to_send(&running, cx);
    cx.simulate_input("echo gap-$((40+2))");
    let hangs = hang(&running);
    cx.simulate_keystrokes("enter");
    until(cx, "its file is there", |cx| {
        page.read_with(cx, |p, _| is_pasted(p))
    });
    lose_link(&running, cx);
    drop(hangs);
    until(cx, "that it waits", |cx| {
        cx.debug_bounds("send-show-0").is_some()
    });
    click(cx, "send-show-0".into());
    until(cx, "that it may have arrived", doubts);
    settle(cx);
    let count = || screen_of(&running, "alpha").matches("echo gap").count();
    let before = count();
    let again = ahjo_testkit::app::held_still(cx, "send-again").center();
    let off: &'static str =
        Box::leak(format!("send-drop-{}::alpha", running.node).into_boxed_str());
    let off = cx.debug_bounds(off).unwrap().center();
    cx.update(|window, cx| {
        press(again, window, cx);
        assert!(is_sending(page.read(cx)));
        press(off, window, cx);
        assert!(page.read(cx).send.targets.is_empty());
    });
    settle(cx);
    assert!(send_shows(cx, "none", "echo gap-$((40+2))"));
    click(cx, format!("send-target-{}::alpha", running.node));
    until(cx, "the doubt again", doubts);
    assert_eq!(count(), before, "it did not go again");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A session renamed while Send is open for it is the one Send is open for:
/// its draft is found under the new name, and it is not told its own name.
#[gpui::test]
fn a_renamed_session_keeps_its_send_draft(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-renamed") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-renamed", cx);
    cx.update(|window, _| window.activate_window());
    open_send_for(&running, "alpha", cx);
    cx.simulate_input("echo renamed-$((40+2))");
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let rename = page.read_with(cx, |p, _| {
        let mut rows = p.session_menu(0, &p.send.targets[0]).into_iter();
        rows.find(|r| r.label.starts_with("Rename")).unwrap().run
    });
    cx.update(|window, cx| rename.unwrap()(window, cx));
    until(cx, "the name's field", |cx| {
        cx.debug_bounds("session-name-field").is_some()
    });
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("gamma");
    cx.simulate_keystrokes("enter");
    until(cx, "gamma on the To line", |cx| {
        send_shows(cx, "gamma", "echo renamed-$((40+2))")
    });
    open_send_for(&running, "gamma", cx);
    assert!(send_shows(cx, "gamma", "echo renamed-$((40+2))"));
    click(cx, "send-go".into());
    until(cx, "gamma ran it", |_| {
        let screen = tmux(&running, &["capture-pane", "-p", "-t", "gamma"]);
        assert!(!screen.contains("session gamma"), "{screen}");
        screen.lines().any(|l| l.trim() == "renamed-42")
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A session whose last send may have arrived stays said so while it is on
/// the To line, whatever comes beside it or in its place for a while.
#[gpui::test]
fn an_unknown_outcome_is_not_forgotten_with_a_new_agent(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-send-unknown") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "send-unknown", cx);
    cx.simulate_keystrokes("ctrl-shift-enter");
    until(cx, "Send opened", |cx| {
        cx.debug_bounds("send-aimed-alpha").is_some()
    });
    cx.simulate_input("echo once");
    let hangs = hang(&running);
    cx.simulate_keystrokes("enter");
    lose_link(&running, cx);
    drop(hangs);
    until(cx, "that it waits", |cx| {
        cx.debug_bounds("send-show-0").is_some()
    });
    click(cx, "send-show-0".into());
    until(cx, "that it may have arrived", doubts);
    add_to_send(cx, "send-target-first".into());
    until(cx, "the new agent", |cx| {
        cx.debug_bounds("send-aimed-new-agent").is_some()
    });
    click(cx, "send-drop-new-agent".into());
    until(cx, "alpha back", |cx| {
        cx.debug_bounds("send-aimed-alpha").is_some()
    });
    assert!(doubts(cx));
    click(cx, format!("send-drop-{}::alpha", running.node));
    until(cx, "alpha off the line", |cx| !doubts(cx));
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Two nodes may each have a session of one name: each is told from the other
/// on its chip and its row, taken off alone, and never added by the name.
#[gpui::test]
fn send_tells_two_sessions_of_one_name_apart(cx: &mut TestAppContext) {
    let (Some(running), Some(other)) = (start("terminals-send-twins"), start("terminals-twins-2"))
    else {
        return;
    };
    let folder = format!("ahjo-terminals-send-twins-{}", std::process::id());
    let folder = std::env::temp_dir().join(folder);
    std::fs::create_dir_all(&folder).unwrap();
    let others = serde_json::json!({ "others": [other.url.clone()] });
    std::fs::write(folder.join("app.json"), others.to_string()).unwrap();
    let (_shell, cx, settings) = open_with_alpha(&running, "send-twins", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "a beta on each node", |cx| {
        page.read_with(cx, |p, _| {
            p.fleet.all.iter().filter(|s| s.name == "beta").count() == 2
        })
    });
    cx.simulate_keystrokes("ctrl-shift-enter");
    until(cx, "Send opened", |cx| cx.debug_bounds("send-to").is_some());
    cx.simulate_keystrokes("tab");
    cx.simulate_input("beta");
    cx.simulate_keystrokes("escape");
    until(cx, "a name of two is nobody's", |cx| {
        cx.debug_bounds("send-stray").is_some()
    });
    click(cx, "send-drop-words".into());
    for node in [&running.node, &other.node] {
        add_to_send(cx, format!("send-target-{node}::beta"));
        cx.simulate_keystrokes("escape");
        until(cx, "the list gone", |cx| {
            cx.debug_bounds("send-offered").is_none()
        });
    }
    until(cx, "both on the line", |cx| {
        cx.debug_bounds("send-aimed-alpha,beta,beta").is_some()
    });
    let said = page.read_with(cx, |p, _| {
        let of = |k: &ahjo_terminals_app::store::sessions::Key| p.send_named(k);
        p.send.targets.iter().map(of).collect::<Vec<_>>()
    });
    assert!(said[1] != said[2], "{said:?}");
    click(cx, format!("send-drop-{}::beta", other.node));
    until(cx, "only the second taken off", |cx| {
        page.read_with(cx, |p, _| {
            p.send
                .targets
                .iter()
                .map(|k| k.node.as_str())
                .eq([running.node.as_str(); 2])
        })
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A second node following the same scratch server is not a sizing viewer.
#[gpui::test]
fn opening_a_session_sizes_it_with_another_node_following(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-second-node") else {
        return;
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let config = format!(
        "[terminals]\nsocket = {:?}\nlaunch = {:?}\n",
        running.socket,
        running.fixture.join("no-launch.conf")
    );
    let second = runtime.block_on(Node::start(AREAS, &config)).unwrap();
    runtime.block_on(ahjo_testkit::tmux::eventually(
        "second node follows alpha",
        || {
            second
                .sessions()
                .list()
                .iter()
                .find(|s| s.name == "alpha" && !s.panes.is_empty())
                .map(|_| ())
        },
    ));
    let second_sessions = second.sessions();
    runtime.block_on(ahjo_testkit::tmux::eventually(
        "second node attaches only to alpha",
        || {
            let sessions = second_sessions.list();
            let pane = sessions
                .iter()
                .find(|s| s.name == "alpha")?
                .panes
                .first()?
                .id;
            second_sessions.screen(pane).map(|_| ())
        },
    ));
    let (_shell, cx, settings) = open_with_alpha(&running, "second-node", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "session claims the tile at its grid", |cx| {
        page.read_with(cx, |p, _| {
            let Some(binding) = p.settings.workspace.shown(0) else {
                return false;
            };
            let Some(session) = p.fleet.session(&binding.key) else {
                return false;
            };
            let Some(grid) = p.launch_grids.borrow()[0] else {
                return false;
            };
            session.foreign == Some(0)
                && session.seat == Some(ahjo_terminals_contract::SizingPane::Mine)
                && tmux(
                    &running,
                    &[
                        "display-message",
                        "-p",
                        "-t",
                        "alpha",
                        "#{window_width}x#{window_height}",
                    ],
                ) == format!("{}x{}", grid.0, grid.1)
        })
    });
    runtime.block_on(second.stop());
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Completion reads the launch user's filesystem even outside Files roots.
#[gpui::test]
fn launcher_completes_a_folder_outside_files_roots(cx: &mut TestAppContext) {
    let Some(running) = start_with_restart_harness("terminals-folder-outside", true, true) else {
        return;
    };
    let chosen = running.fixture.join("subfolder");
    std::fs::create_dir(&chosen).unwrap();
    let settings = ahjo_testkit::fresh_dir("folder-outside-settings").join("app.json");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, path) = (running.url.clone(), settings.clone());
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[terminals], Some(url), Some(path), window, cx)
    });
    until(cx, "fake harness offered", |cx| {
        cx.debug_bounds("harness-0-fake").is_some()
    });
    click(cx, "harness-0-fake".into());
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.update(|window, cx| {
        page.update(cx, |p, cx| {
            p.launchers[0].update(cx, |l, cx| l.focus_first(window, cx))
        })
    });
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(&format!("{}/sub", running.fixture.display()));
    let row: &'static str =
        Box::leak(format!("folder-row-0-{}", chosen.display()).into_boxed_str());
    until(cx, "folder completion", |cx| cx.debug_bounds(row).is_some());
    until(cx, "button names the typed folder", |cx| {
        cx.debug_bounds("launch-label-0-Launch fake in sub")
            .is_some()
    });
    cx.simulate_keystrokes("tab");
    until(cx, "button names the completed folder", |cx| {
        cx.debug_bounds("launch-label-0-Launch fake in subfolder")
            .is_some()
    });
    // With nothing left to complete, Tab goes on to the flags.
    cx.simulate_keystrokes("tab end");
    cx.simulate_input(" --tabbed");
    until(cx, "typed into the flags", |cx| {
        cx.debug_bounds("flag-line-0---marker --tabbed").is_some()
    });
    scroll_to_launch(cx, "launcher-scroll-0");
    until(cx, "launch available", |cx| {
        cx.debug_bounds("launch-0")
            .zip(cx.debug_bounds("launcher-scroll-0"))
            .is_some_and(|(button, viewport)| viewport.contains(&button.center()))
    });
    click(cx, "launch-0".into());
    let expected = format!("{}|--marker --tabbed", chosen.display());
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        cx.run_until_parked();
        let runs = std::fs::read_to_string(running.fixture.join("runs")).unwrap_or_default();
        if runs.lines().any(|line| {
            line.split_once('|').is_some_and(|(folder, flags)| {
                std::path::Path::new(folder).canonicalize().ok() == chosen.canonicalize().ok()
                    && flags == "--marker --tabbed"
            })
        }) {
            break;
        }
        let status = shell.read_with(cx, |s, cx| {
            s.hub()
                .read(cx)
                .frame
                .read(cx)
                .status
                .as_ref()
                .map(|s| s.text.clone())
        });
        assert!(
            Instant::now() < deadline,
            "expected {expected:?}, runs {runs:?}, status {status:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    // A folder that started a session is offered next time.
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "the folder joins the recent ones", |cx| {
        page.read_with(cx, |p, _| {
            p.settings
                .launched_folders
                .values()
                .flatten()
                .any(|f| f.contains("subfolder"))
        })
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A launch the node refused says why on the launcher's problem line, and
/// leaves its folder out of the recent ones, so
/// the next launch does not start from a folder that is not there.
#[gpui::test]
fn a_failed_launch_is_not_offered_again(cx: &mut TestAppContext) {
    let Some(running) = start_with_restart_harness("terminals-failed-folder", true, true) else {
        return;
    };
    let settings = ahjo_testkit::fresh_dir("failed-folder-settings").join("app.json");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, path) = (running.url.clone(), settings.clone());
    let (_shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[terminals], Some(url), Some(path), window, cx)
    });
    until(cx, "fake harness offered", |cx| {
        cx.debug_bounds("harness-0-fake").is_some()
    });
    let missing = running.fixture.join("not-there");
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    cx.update(|window, cx| {
        page.update(cx, |p, cx| {
            p.launchers[0].update(cx, |l, cx| l.focus_first(window, cx))
        })
    });
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input(&missing.display().to_string());
    cx.simulate_keystrokes("enter");
    until(cx, "the node refused", |cx| {
        cx.debug_bounds("launch-problem-0").is_some()
    });
    page.read_with(cx, |p, _| {
        let recent: Vec<&String> = p.settings.launched_folders.values().flatten().collect();
        assert!(
            !recent.iter().any(|f| f.contains("not-there")),
            "{recent:?}"
        );
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Opening the app and following idle sessions must not make them look busy.
#[gpui::test]
fn connecting_the_app_preserves_idle_session_activity(cx: &mut TestAppContext) {
    let Some(running) = start_config("terminals-idle-journey", false, false, false, true) else {
        return;
    };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let read = || {
        let args = ["list", "--json", "--node", &running.url].map(str::to_owned);
        let mut output = Vec::new();
        assert_eq!(
            runtime
                .block_on(ahjo_node_kit::cli::run("session", &args, &mut output))
                .unwrap(),
            0
        );
        serde_json::from_slice::<serde_json::Value>(&output).unwrap()
    };
    let deadline = Instant::now() + Duration::from_secs(15);
    let baseline = loop {
        let value = read();
        let sessions = value["sessions"].as_array().unwrap();
        if sessions.len() == 2
            && sessions
                .iter()
                .all(|s| s["active"] == false && s["last_output"].is_number())
        {
            break sessions
                .iter()
                .map(|s| {
                    (
                        s["name"].as_str().unwrap().to_string(),
                        s["last_output"].clone(),
                    )
                })
                .collect::<std::collections::BTreeMap<_, _>>();
        }
        assert!(
            Instant::now() < deadline,
            "sessions did not become idle: {value}"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    // Make a changed activity timestamp observable even though the CLI
    // reports whole seconds.
    let newest = baseline
        .values()
        .filter_map(serde_json::Value::as_u64)
        .max()
        .unwrap();
    while std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        <= newest + 1
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    let config = format!(
        "[terminals]\nsocket = {:?}\nlaunch = {:?}\n",
        running.socket,
        running.fixture.join("no-launch.conf")
    );
    let second = runtime.block_on(Node::start(AREAS, &config)).unwrap();
    // Nobody looks at the second node, so it lists when asked.
    let second_lists = |what: &str, check: &dyn Fn(&[ahjo_term::engine::SessionInfo]) -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let sessions = runtime.block_on(second.sessions().listed()).unwrap();
            if check(&sessions) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "second node: {what}: {sessions:?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    let seconds = |s: &ahjo_term::engine::SessionInfo| {
        s.activity
            .last_output
            .and_then(|at| at.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|age| age.as_secs())
    };
    second_lists(
        "lists both sessions with their old output times",
        &|sessions| {
            sessions.len() == 2
                && sessions
                    .iter()
                    .all(|s| seconds(s) == baseline[&s.name].as_u64())
        },
    );
    let (_shell, cx, settings) = open_with_alpha(&running, "idle-journey", cx);
    // The window sizes its session even while another follower watches.
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "app follows the session", |cx| {
        page.read_with(cx, |p, _| {
            p.fleet.all.iter().any(|s| {
                s.name == "alpha" && s.seat == Some(ahjo_terminals_contract::SizingPane::Mine)
            })
        })
    });
    let after = read();
    for session in after["sessions"].as_array().unwrap() {
        let name = session["name"].as_str().unwrap();
        assert_eq!(
            session["last_output"], baseline[name],
            "{name} changed idle time on connect: {after}"
        );
        assert_eq!(
            session["active"], false,
            "{name} became active on connect: {after}"
        );
    }
    for session in second.sessions().list() {
        assert_eq!(
            session
                .activity
                .last_output
                .unwrap()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
            baseline[&session.name].as_u64().unwrap(),
            "second node changed {} on app connection",
            session.name
        );
    }
    // Output within a second of the app's resize can count as the shell's
    // redraw (while the engine captures the resized pane it cannot compare
    // screens), and a loaded machine can stretch that capture. So a fresh
    // line goes out every 1.5 s until the page sees it: one lands after the
    // resize settles, and steady output keeps the session active long
    // enough for the page to hear of it.
    let mut typed: Option<Instant> = None;
    let mut lines = 0;
    until(cx, "actual output marks the session active", |cx| {
        if typed.is_none_or(|at| at.elapsed() >= Duration::from_millis(1500)) {
            lines += 1;
            tmux(
                &running,
                &[
                    "send-keys",
                    "-t",
                    "alpha",
                    &format!("printf 'real-output-{lines}\\n'"),
                    "Enter",
                ],
            );
            typed = Some(Instant::now());
        }
        page.read_with(cx, |p, _| {
            p.fleet
                .all
                .iter()
                .any(|s| s.name == "alpha" && s.active == Some(true))
        })
    });
    let after_output = read();
    let alpha = after_output["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "alpha")
        .unwrap();
    assert!(alpha["last_output"].as_u64().unwrap() > baseline["alpha"].as_u64().unwrap());
    second_lists("observes actual output", &|sessions| {
        let of = |name: &str| sessions.iter().find(|s| s.name == name).and_then(seconds);
        of("alpha") > baseline["alpha"].as_u64() && of("beta") == baseline["beta"].as_u64()
    });
    runtime.block_on(second.stop());
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Ctrl+wheel and Ctrl+= over a terminal zoom that one terminal; Ctrl+0
/// puts it back on the Settings size. Peek zooms its own text, takes what
/// is typed, and never sizes the session it shows.
#[gpui::test]
fn ctrl_wheel_zooms_the_terminal_under_it_and_peek_is_typed_into(cx: &mut TestAppContext) {
    let Some(running) = start("zoom-and-peek") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "zoom-and-peek", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    // A notch of the wheel, as the platforms report it: three lines.
    let ctrl_wheel = |cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>, notches: f32| {
        cx.simulate_event(gpui::ScrollEvent {
            position: at,
            delta: gpui::ScrollDelta::Lines(gpui::point(0., 3. * notches)),
            modifiers: Modifiers::control(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        cx.run_until_parked();
    };
    let window_font = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| p.settings.workspace.windows()[0].font)
    };
    let at = cx.debug_bounds("window-0").expect("window 0").center();
    ctrl_wheel(cx, at, 2.);
    assert_eq!(window_font(cx), Some(16), "two notches in");
    page.read_with(cx, |p, _| {
        assert!(p.histories.is_empty(), "a zoom does not read back");
        assert_eq!(p.settings.font_size, 14., "Settings keeps its size");
    });
    cx.simulate_keystrokes("ctrl--");
    assert_eq!(window_font(cx), Some(15));
    cx.simulate_keystrokes("ctrl-0");
    assert_eq!(window_font(cx), None, "Ctrl+0 back on the Settings size");
    // The app zoomed by the wheel over the tab bar: while its note shows,
    // Ctrl+0 is the app's, though the terminal has the keyboard
    // (ahjo-fdjd); after that it is the terminal's again.
    let app_size =
        |cx: &mut VisualTestContext| shell.read_with(cx, |s, cx| s.hub().read(cx).settings.size);
    let bar = cx
        .debug_bounds("keys-toggle")
        .expect("the tab bar")
        .center();
    ctrl_wheel(cx, bar, 1.);
    assert_eq!(app_size(cx), 105);
    cx.simulate_keystrokes("ctrl-0");
    cx.run_until_parked();
    assert_eq!((app_size(cx), window_font(cx)), (100, None));

    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    click(cx, format!("row-{}::beta", running.node));
    until(cx, "Peek's terminal", |cx| {
        cx.debug_bounds("peek-body").is_some()
    });
    cx.simulate_input("echo peek-$((6*7))");
    cx.simulate_keystrokes("enter");
    until(cx, "beta to run what was typed in Peek", |_| {
        tmux(&running, &["capture-pane", "-p", "-t", "beta"]).contains("peek-42")
    });
    let over = cx.debug_bounds("peek-body").expect("Peek").center();
    // Peek is drawn in the last place the page lays terminals out.
    let filled = page.read_with(cx, |p, _| p.geo.borrow().last().unwrap().font);
    let filled = filled.expect("Peek drawn") as u8;
    assert!(
        filled > 14,
        "unzoomed, Peek fills its room past the Settings size"
    );
    // Peek zooms past the fitted size like every other view: its text
    // grows and the view follows the cursor, the session keeps its size.
    ctrl_wheel(cx, over, 1.);
    page.read_with(cx, |p, _| {
        assert_eq!(
            p.settings.peek_font,
            Some(filled + 1),
            "Peek grows past the fit"
        );
        assert_eq!(
            p.geo.borrow().last().unwrap().font,
            Some(f32::from(filled + 1))
        );
    });
    ctrl_wheel(cx, over, -2.);
    page.read_with(cx, |p, _| {
        assert_eq!(
            p.settings.peek_font,
            Some(filled - 1),
            "Peek zooms its own text"
        );
        assert_eq!(p.settings.workspace.windows()[0].font, None);
        let beta = p.fleet.all.iter().find(|s| s.name == "beta").unwrap();
        let pane = beta.panes[0].id;
        assert!(
            p.fleet.claimed(&beta.node, pane).is_none(),
            "Peek asked tmux for no size"
        );
    });
    cx.simulate_keystrokes("ctrl-0");
    page.read_with(cx, |p, _| {
        assert_eq!(p.settings.peek_font, None, "Ctrl+0 fills Peek again")
    });
    cx.simulate_keystrokes("shift-escape");
    until(cx, "Shift+Escape closes Peek", |cx| {
        cx.debug_bounds("peek").is_none()
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A session's name is edited where it was asked for: in its window's tag
/// from the window's menu, in its rail row from the row's, by the one
/// rule of a rename in place: Esc keeps the name, and a click elsewhere
/// renames it as Enter does.
#[gpui::test]
fn a_session_is_renamed_where_its_name_is_shown(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-rename-in-place") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "rename-in-place", cx);
    // Focus leaving a field is seen only in an active window.
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let key = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "alpha".into(),
    };
    let row: &'static str = Box::leak(format!("row-{}::alpha", running.node).into_boxed_str());
    let rename = |cx: &mut VisualTestContext, from_rail: bool| {
        let act = page.read_with(cx, |p, _| {
            let items = if from_rail {
                p.row_menu(&key)
            } else {
                p.session_menu(0, &key)
            };
            items
                .into_iter()
                .find(|r| r.label.starts_with("Rename"))
                .expect("the menu renames")
                .run
                .unwrap()
        });
        cx.update(|window, cx| act(window, cx));
        until(cx, "the name's field", |cx| {
            cx.debug_bounds("session-name-field").is_some()
        });
        cx.debug_bounds("session-name-field").unwrap()
    };

    // From the window's menu: in its tag, over the window, not in the rail.
    let field = rename(cx, false);
    let window = cx.debug_bounds("window-0").expect("the window");
    let rail_row = cx.debug_bounds(row).expect("alpha's row");
    assert!(
        field.left() >= window.left() && field.right() <= window.right(),
        "{field:?} in window {window:?}"
    );
    assert!(
        field.bottom() <= window.top() + px(40.),
        "{field:?} in the head"
    );
    assert!(!rail_row.intersects(&field), "not in the rail");
    cx.simulate_input("dropped");
    cx.simulate_keystrokes("escape");
    until(cx, "Esc closes it", |cx| {
        cx.debug_bounds("session-name-field").is_none()
    });
    cx.run_until_parked();
    assert!(
        page.read_with(cx, |p, _| p.renames.is_empty()
            && p.fleet.session(&key).is_some()),
        "Esc keeps the name"
    );

    // From the rail row's menu: in the row. A click elsewhere renames it.
    let field = rename(cx, true);
    let rail_row = cx.debug_bounds(row).expect("alpha's row");
    assert!(
        rail_row.contains(&field.center()),
        "{field:?} in {rail_row:?}"
    );
    cx.simulate_input("kept");
    cx.simulate_click(window.center(), Modifiers::none());
    until(cx, "a click elsewhere closes it", |cx| {
        cx.debug_bounds("session-name-field").is_none()
    });
    let kept = Key {
        name: "kept".into(),
        ..key.clone()
    };
    until(cx, "alpha renamed kept", |cx| {
        page.read_with(cx, |p, _| p.fleet.session(&kept).is_some())
    });

    // Enter renames it.
    let kept_row: &'static str = Box::leak(format!("row-{}::kept", running.node).into_boxed_str());
    until(cx, "kept in the rail", |cx| {
        cx.debug_bounds(kept_row).is_some()
    });
    let act = page.read_with(cx, |p, _| {
        p.row_menu(&kept)
            .into_iter()
            .find(|r| r.label.starts_with("Rename"))
            .and_then(|r| r.run)
            .expect("the menu renames")
    });
    cx.update(|window, cx| act(window, cx));
    until(cx, "the name's field", |cx| {
        cx.debug_bounds("session-name-field").is_some()
    });
    // A name another session has, or one no session can have, is refused
    // with the field still open on it, so what is typed next goes there.
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    for refused in ["beta", "a:b"] {
        cx.simulate_input(refused);
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("session-name-field").is_some(),
            "{refused} closed the field"
        );
        assert!(page.read_with(cx, |p, _| p.renames.is_empty()), "{refused}");
        cx.simulate_keystrokes("ctrl-a");
    }
    // Refused as the keyboard leaves it, the field closes and the name stays;
    // the next rename opens as ever.
    cx.simulate_input("beta");
    cx.simulate_keystrokes("enter");
    cx.simulate_click(window.center(), Modifiers::none());
    until(cx, "a refused name left behind", |cx| {
        cx.debug_bounds("session-name-field").is_none()
    });
    assert!(page.read_with(cx, |p, _| p.renames.is_empty()
        && p.fleet.session(&kept).is_some()));
    let beta_row: &'static str = Box::leak(format!("row-{}::beta", running.node).into_boxed_str());
    // Each is asked for while the one before stands refused.
    for (row, typed) in [(kept_row, "beta"), (beta_row, "kept"), (kept_row, "")] {
        ahjo_testkit::app::right_click(cx, row);
        click(cx, "menu-label-Rename…".into());
        until(cx, "the name's field in its row", |cx| {
            let row = cx.debug_bounds(row).unwrap();
            cx.debug_bounds("session-name-field")
                .is_some_and(|f| row.contains(&f.center()))
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("session-name-field").is_some(), "it stays");
        if !typed.is_empty() {
            cx.simulate_input(typed);
            cx.simulate_keystrokes("enter");
            cx.run_until_parked();
        }
    }
    cx.simulate_input("omega");
    cx.simulate_keystrokes("enter");
    let renamed = Key {
        name: "omega".into(),
        ..key.clone()
    };
    until(cx, "kept renamed omega", |cx| {
        page.read_with(cx, |p, _| p.fleet.session(&renamed).is_some())
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A name the node refuses is still in its field, with why: the app had not
/// heard of the session that has it (ahjo-77hp).
#[gpui::test]
fn a_name_the_node_refuses_stays_in_its_field(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-rename-refused") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "rename-refused", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let key = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "alpha".into(),
    };
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    let rename = page.read_with(cx, |p, _| {
        let items = p.row_menu(&key).into_iter();
        let mut renames = items.filter(|r| r.label.starts_with("Rename"));
        renames
            .next()
            .and_then(|r| r.run)
            .expect("the menu renames")
    });
    cx.update(|window, cx| rename(window, cx));
    until(cx, "the name's field", |cx| {
        cx.debug_bounds("session-name-field").is_some()
    });
    cx.simulate_input("beta");
    page.update(cx, |p, cx| {
        let node = p.fleet.get_mut(&running.node).unwrap();
        node.sessions.retain(|s| s.name != "beta");
        p.fleet.all.retain(|s| s.name != "beta");
        p.name_edit.update(cx, |e, cx| e.commit(cx));
    });
    let said = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, cx| {
            let status = s.hub().read(cx).frame.read(cx).status.clone();
            status.map(|s| s.text).unwrap_or_default()
        })
    };
    // Its answer is taken only as the app next runs.
    let is_asked = page.read_with(cx, |p, _| !p.renames.is_empty());
    assert!(is_asked, "the node was not asked: {}", said(cx));
    until(cx, "the node's answer", |cx| {
        page.read_with(cx, |p, _| p.renames.is_empty())
    });
    let said = said(cx);
    assert!(said.contains("Could not rename alpha to beta"), "{said}");
    assert!(cx.debug_bounds("session-name-field").is_some(), "{said}");
    let typed = page.read_with(cx, |p, cx| p.name_edit.read(cx).text(cx));
    assert_eq!(typed, "beta");
    // The keyboard is still in it.
    cx.simulate_input("2");
    cx.simulate_keystrokes("enter");
    let renamed = Key {
        name: "beta2".into(),
        ..key
    };
    until(cx, "alpha renamed beta2, its field closed", |cx| {
        page.read_with(cx, |p, _| p.fleet.session(&renamed).is_some())
            && cx.debug_bounds("session-name-field").is_none()
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Opens the name field of `key` from its rail row's menu, or its window's.
fn rename_from_menu(
    page: &Entity<Terminals>,
    key: &Key,
    from_rail: bool,
    cx: &mut VisualTestContext,
) {
    let run = page.read_with(cx, |p, _| {
        let items = match from_rail {
            true => p.row_menu(key),
            false => p.session_menu(0, key),
        };
        let rename = items.into_iter().find(|r| r.label.starts_with("Rename"));
        rename.and_then(|r| r.run).expect("the menu renames")
    });
    cx.update(|window, cx| run(window, cx));
    until(cx, "the name's field", |cx| {
        cx.debug_bounds("session-name-field").is_some()
    });
}

/// Types `name` over what is in the name field and keeps it, as Enter does,
/// with no turn for the app to hear a node's answer in.
fn commit_name(page: &Entity<Terminals>, name: &str, cx: &mut VisualTestContext) {
    let edit = page.read_with(cx, |p, _| p.name_edit.clone());
    edit.update(cx, |e, cx| {
        e.field().update(cx, |f, cx| f.set(name, false, cx));
        e.commit(cx);
    });
}

/// Types `name` as [`commit_name`] does, and leaves the field.
fn leave_name(page: &Entity<Terminals>, name: &str, cx: &mut VisualTestContext) {
    let edit = page.read_with(cx, |p, _| p.name_edit.clone());
    cx.update(|window, cx| {
        window.blur(cx);
        edit.update(cx, |e, cx| {
            e.field().update(cx, |f, cx| f.set(name, false, cx));
            e.commit(cx);
        });
    });
}

/// Takes beta from what the app lists, so only the node knows its name is
/// taken.
fn forget_beta(p: &mut Terminals, node: &str) {
    let known = p.fleet.get_mut(node).unwrap();
    known.sessions.retain(|s| s.name != "beta");
    p.fleet.all.retain(|s| s.name != "beta");
}

/// A name refused after the keyboard left its field is offered again on the
/// status line, in the window it was typed in or, once that has let the
/// session go, in the rail (ahjo-8g52).
#[gpui::test]
fn a_name_refused_after_its_field_closed_is_taken_up_again(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-rename-again") else {
        return;
    };
    let (_, cx, settings) = open_with_alpha(&running, "rename-again", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let key = Key {
        node: running.node.clone(),
        user: String::new(),
        name: "alpha".into(),
    };
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    rename_from_menu(&page, &key, false, cx);
    cx.simulate_input("beta");
    page.update(cx, |p, _| forget_beta(p, &running.node));
    let window = cx.debug_bounds("window-0").expect("the window");
    cx.simulate_click(window.center(), Modifiers::none());
    until(cx, "the node's refusal", |cx| {
        page.read_with(cx, |p, _| p.renames.is_empty())
            && cx.debug_bounds("status-action").is_some()
    });
    let has_keyboard = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let field = page.read(cx).name_edit.clone();
            gpui::Focusable::focus_handle(field.read(cx), cx).is_focused(window)
        })
    };
    assert!(cx.debug_bounds("session-name-field").is_none());
    assert!(!has_keyboard(cx), "the keyboard is where the user went");

    let typed =
        |cx: &mut VisualTestContext| page.read_with(cx, |p, cx| p.name_edit.read(cx).text(cx));
    click(cx, "status-action".into());
    until(cx, "the name's field in its window", |cx| {
        let field = cx.debug_bounds("session-name-field");
        field.is_some_and(|field| window.contains(&field.center()))
    });
    assert_eq!(typed(cx), "beta");
    assert!(has_keyboard(cx));

    // Left again with the name still refused, by the app now that it lists
    // beta, and the window has let alpha go; the rail is shut.
    until(cx, "beta listed again", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    cx.simulate_click(window.center(), Modifiers::none());
    until(cx, "the name left behind", |cx| {
        cx.debug_bounds("session-name-field").is_none()
    });
    page.update(cx, |p, _| p.settings.workspace.unbind(0, &key));
    cx.simulate_keystrokes("ctrl-shift-s");
    let row: &'static str = Box::leak(format!("row-{}::alpha", running.node).into_boxed_str());
    until(cx, "the rail shut", |cx| cx.debug_bounds(row).is_none());
    click(cx, "status-action".into());
    until(cx, "the name's field in the rail", |cx| {
        let field = cx.debug_bounds("session-name-field");
        let row = cx.debug_bounds(row);
        field.is_some_and(|field| row.is_some_and(|row| row.contains(&field.center())))
    });
    assert_eq!(typed(cx), "beta");
    cx.simulate_input("beta2");
    cx.simulate_keystrokes("enter");
    let renamed = Key {
        name: "beta2".into(),
        ..key
    };
    until(cx, "alpha renamed beta2", |cx| {
        page.read_with(cx, |p, _| p.fleet.session(&renamed).is_some())
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A second name typed while the node has the first is asked for once the
/// first is answered, done or refused, and one still being typed then keeps
/// its field (ahjo-wejr).
#[gpui::test]
fn a_second_name_waits_for_the_first(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-rename-twice") else {
        return;
    };
    let (_, cx, settings) = open_with_alpha(&running, "rename-twice", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let named = |name: &str| Key {
        node: running.node.clone(),
        user: String::new(),
        name: name.into(),
    };
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    let settled = |cx: &mut VisualTestContext, name: &str| {
        until(cx, name, |cx| {
            page.read_with(cx, |p, _| {
                p.renames.is_empty() && p.fleet.session(&named(name)).is_some()
            }) && cx.debug_bounds("session-name-field").is_none()
        });
        let shown = page.read_with(cx, |p, _| p.settings.workspace.shown(0).cloned());
        assert_eq!(shown.expect("its tag").key, named(name));
    };

    rename_from_menu(&page, &named("alpha"), true, cx);
    commit_name(&page, "one", cx);
    commit_name(&page, "two", cx);
    let asked = page.read_with(cx, |p, _| p.renames.len());
    assert_eq!(asked, 1, "one name at a time");
    settled(cx, "two");

    // The first refused, the second is asked for all the same.
    rename_from_menu(&page, &named("two"), false, cx);
    page.update(cx, |p, _| forget_beta(p, &running.node));
    commit_name(&page, "beta", cx);
    commit_name(&page, "three", cx);
    settled(cx, "three");

    // The first is done while the second is being typed, in the rail, whose
    // rows go by the node's list.
    rename_from_menu(&page, &named("three"), true, cx);
    commit_name(&page, "four", cx);
    page.update(cx, |p, cx| {
        let field = p.name_edit.read(cx).field().clone();
        field.update(cx, |f, cx| f.set("fi", false, cx));
    });
    until(cx, "three renamed four", |cx| {
        page.read_with(cx, |p, _| {
            p.renames.is_empty() && p.fleet.session(&named("four")).is_some()
        })
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("session-name-field").is_some());
    cx.simulate_keystrokes("end");
    cx.simulate_input("ve");
    cx.simulate_keystrokes("enter");
    settled(cx, "five");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Has the node refuse "beta" for session `key` after the keyboard left the
/// field, so the status line offers the name again.
fn refused_behind(
    page: &Entity<Terminals>,
    running: &Running,
    key: &Key,
    cx: &mut VisualTestContext,
) {
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.all.iter().any(|s| s.name == "beta"))
    });
    rename_from_menu(page, key, true, cx);
    page.update(cx, |p, _| forget_beta(p, &running.node));
    leave_name(page, "beta", cx);
    until(cx, "the node's refusal", |cx| {
        page.read_with(cx, |p, _| {
            p.renames.is_empty() && p.fleet.all.iter().any(|s| s.name == "beta")
        }) && cx.debug_bounds("status-action").is_some()
    });
}

/// A refused name is offered for the session it was typed for, also once
/// another client gave that one another name, and a new session its old one
/// (ahjo-8g52).
#[gpui::test]
fn a_refused_name_is_offered_for_its_own_session(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-rename-moved") else {
        return;
    };
    let (_, cx, settings) = open_with_alpha(&running, "rename-moved", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let named = |name: &str| Key {
        node: running.node.clone(),
        user: String::new(),
        name: name.into(),
    };
    let id = |cx: &mut VisualTestContext, name: &str| {
        page.read_with(cx, |p, _| {
            p.fleet.session(&named(name)).map(|s| s.id.clone())
        })
    };
    let first = id(cx, "alpha").expect("alpha");
    refused_behind(&page, &running, &named("alpha"), cx);

    tmux(&running, &["rename-session", "-t", "=alpha", "moved"]);
    until(cx, "alpha renamed", |cx| id(cx, "moved").is_some());
    click(cx, "status-action".into());
    until(cx, "the name's field", |cx| {
        cx.debug_bounds("session-name-field").is_some()
    });
    assert_eq!(
        page.read_with(cx, |p, cx| p.name_edit.read(cx).text(cx)),
        "beta"
    );
    // Left again, it is refused again.
    leave_name(&page, "beta", cx);
    until(cx, "the field closed", |cx| {
        cx.debug_bounds("session-name-field").is_none()
    });

    tmux(&running, &["new-session", "-d", "-s", "alpha"]);
    until(cx, "a new alpha", |cx| id(cx, "alpha").is_some());
    let second = id(cx, "alpha");
    click(cx, "status-action".into());
    until(cx, "the name's field again", |cx| {
        cx.debug_bounds("session-name-field").is_some()
    });
    commit_name(&page, "gamma", cx);
    until(cx, "a session renamed gamma", |cx| {
        id(cx, "gamma").is_some()
    });
    assert_eq!(id(cx, "gamma"), Some(first));
    assert_eq!(id(cx, "alpha"), second);
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Taking up a refused name keeps the one being typed for another session,
/// as leaving its field does (ahjo-8g52).
#[gpui::test]
fn a_refused_name_taken_up_keeps_the_one_being_typed(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-rename-both") else {
        return;
    };
    let (_, cx, settings) = open_with_alpha(&running, "rename-both", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let named = |name: &str| Key {
        node: running.node.clone(),
        user: String::new(),
        name: name.into(),
    };
    refused_behind(&page, &running, &named("alpha"), cx);
    rename_from_menu(&page, &named("beta"), true, cx);
    cx.simulate_input("gamma");
    click(cx, "status-action".into());
    until(cx, "beta renamed gamma", |cx| {
        page.read_with(cx, |p, _| {
            p.renames.is_empty() && p.fleet.session(&named("gamma")).is_some()
        })
    });
    let is_typed_in = cx.update(|window, cx| {
        let field = page.read(cx).name_edit.clone();
        gpui::Focusable::focus_handle(field.read(cx), cx).is_focused(window)
    });
    assert!(is_typed_in, "the keyboard is in the name taken up");
    assert!(cx.debug_bounds("session-name-field").is_some());
    assert_eq!(
        page.read_with(cx, |p, cx| p.name_edit.read(cx).text(cx)),
        "beta"
    );
    // Its name is free now.
    cx.simulate_keystrokes("enter");
    until(cx, "alpha renamed beta", |cx| {
        page.read_with(cx, |p, _| {
            p.fleet.session(&named("beta")).is_some() && p.fleet.session(&named("alpha")).is_none()
        })
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A second name refused while the node has the first is still offered once
/// the first is done, for the session under its new name, or refused
/// (ahjo-wejr).
#[gpui::test]
fn a_second_name_refused_is_offered_after_the_first(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-rename-second") else {
        return;
    };
    let (_, cx, settings) = open_with_alpha(&running, "rename-second", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let named = |name: &str| Key {
        node: running.node.clone(),
        user: String::new(),
        name: name.into(),
    };
    until(cx, "beta listed", |cx| {
        page.read_with(cx, |p, _| p.fleet.session(&named("beta")).is_some())
    });
    rename_from_menu(&page, &named("alpha"), false, cx);
    commit_name(&page, "one", cx);
    leave_name(&page, "beta", cx);
    let asked = page.read_with(cx, |p, _| p.renames.len());
    assert_eq!(asked, 1, "the node has yet to answer the first");
    until(cx, "alpha renamed one", |cx| {
        page.read_with(cx, |p, _| {
            p.renames.is_empty() && p.fleet.session(&named("one")).is_some()
        })
    });
    assert!(cx.debug_bounds("session-name-field").is_none());
    click(cx, "status-action".into());
    until(cx, "the name's field", |cx| {
        cx.debug_bounds("session-name-field").is_some()
    });
    assert_eq!(
        page.read_with(cx, |p, cx| p.name_edit.read(cx).text(cx)),
        "beta"
    );
    commit_name(&page, "two", cx);
    until(cx, "one renamed two", |cx| {
        page.read_with(cx, |p, _| {
            p.renames.is_empty() && p.fleet.session(&named("two")).is_some()
        })
    });

    // The first is refused too: the one typed last is offered.
    rename_from_menu(&page, &named("two"), false, cx);
    page.update(cx, |p, _| forget_beta(p, &running.node));
    commit_name(&page, "beta", cx);
    leave_name(&page, "a:b", cx);
    until(cx, "the node's refusal", |cx| {
        page.read_with(cx, |p, _| p.renames.is_empty())
    });
    click(cx, "status-action".into());
    until(cx, "the name's field again", |cx| {
        cx.debug_bounds("session-name-field").is_some()
    });
    assert_eq!(
        page.read_with(cx, |p, cx| p.name_edit.read(cx).text(cx)),
        "a:b"
    );
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A session's menu left open kills the session it was opened on, not a new
/// one that took its name meanwhile.
#[gpui::test]
fn a_menu_kills_the_session_it_was_opened_on(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-kill-moved") else {
        return;
    };
    let (_, cx, settings) = open_with_alpha(&running, "kill-moved", cx);
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let named = |name: &str| Key {
        node: running.node.clone(),
        user: String::new(),
        name: name.into(),
    };
    let has = |cx: &mut VisualTestContext, name: &str| {
        page.read_with(cx, |p, _| p.fleet.session(&named(name)).is_some())
    };
    let kill = page.read_with(cx, |p, _| {
        let rows = p.row_menu(&named("alpha"));
        let kill = rows.into_iter().find(|r| r.label.starts_with("Kill"));
        kill.and_then(|r| r.run).expect("the menu kills")
    });
    tmux(&running, &["rename-session", "-t", "=alpha", "moved"]);
    tmux(&running, &["new-session", "-d", "-s", "alpha"]);
    until(cx, "both listed", |cx| {
        let known = page.read_with(cx, |p, _| p.fleet.all.iter().all(|s| s.created.is_some()));
        known && has(cx, "moved") && has(cx, "alpha")
    });
    cx.update(|window, cx| kill(window, cx));
    until(cx, "a session killed", |cx| {
        !has(cx, "moved") || !has(cx, "alpha")
    });
    assert!(has(cx, "alpha"), "the new session runs on");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Peek, offered where a message arrived, shows the session it went to, not
/// a new one that took its name meanwhile.
#[gpui::test]
fn peek_after_a_send_shows_the_session_it_went_to(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-peek-moved") else {
        return;
    };
    let (_, cx, settings) = open_with_alpha(&running, "peek-moved", cx);
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let body = page
        .read_with(cx, |p, _| p.geo.borrow()[0].body)
        .expect("alpha's window");
    cx.simulate_click(body.center(), Modifiers::none());
    let message = ":\n".repeat(6);
    cx.write_to_clipboard(gpui::ClipboardItem::new_string(message));
    cx.simulate_keystrokes("ctrl-v");
    until(cx, "Send aimed at alpha", |cx| {
        cx.debug_bounds("send-aimed-alpha").is_some()
    });
    cx.simulate_keystrokes("enter");
    until(cx, "the word that it arrived", |cx| {
        cx.debug_bounds("send-go").is_none() && cx.debug_bounds("status-action").is_some()
    });
    tmux(&running, &["rename-session", "-t", "=alpha", "moved"]);
    tmux(&running, &["new-session", "-d", "-s", "alpha"]);
    until(cx, "both listed", |cx| {
        page.read_with(cx, |p, _| {
            let has = |name: &str| p.fleet.all.iter().any(|s| s.name == name);
            has("alpha") && has("moved")
        })
    });
    click(cx, "status-action".into());
    until(cx, "Peek", |cx| page.read_with(cx, |p, _| p.peek.is_some()));
    let peeked = page.read_with(cx, |p, _| p.peek.as_ref().map(|peek| peek.key.name.clone()));
    assert_eq!(peeked.as_deref(), Some("moved"));
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// What the status line says.
fn said(shell: &Entity<Shell>, cx: &mut VisualTestContext) -> String {
    let status = shell.read_with(cx, |s, cx| s.hub().read(cx).frame.read(cx).status.clone());
    status.map(|s| s.text.to_string()).unwrap_or_default()
}

/// Gives alpha the name "moved" and beta the name "alpha" in what the app
/// lists, both in one list, as two clients at once would.
fn swap_names(p: &mut Terminals, node: &str) {
    let renamed = |sessions: &mut Vec<ahjo_terminals_contract::Session>| {
        for s in sessions {
            s.name = match s.name.as_str() {
                "alpha" => "moved".into(),
                "beta" => "alpha".into(),
                other => other.into(),
            };
        }
    };
    renamed(&mut p.fleet.get_mut(node).unwrap().sessions);
    renamed(&mut p.fleet.all);
}

/// Waits until the app lists alpha and beta with when they were made, and
/// gives their ids.
fn both_known(
    page: &Entity<Terminals>,
    node: &str,
    cx: &mut VisualTestContext,
) -> [(Key, String); 2] {
    ["alpha", "beta"].map(|name| {
        let key = Key {
            node: node.into(),
            user: String::new(),
            name: name.into(),
        };
        let known = |cx: &mut VisualTestContext| {
            page.read_with(cx, |p, _| {
                let s = p.fleet.session(&key)?;
                s.created.map(|_| s.id.clone())
            })
        };
        until(cx, "a session and when it was made", |cx| {
            known(cx).is_some()
        });
        let id = known(cx).unwrap();
        (key, id)
    })
}

/// While the node has not said when the session with alpha's id was made, it
/// may be another's after a restart of tmux: Kill leaves it alone (ahjo-8g52).
#[gpui::test]
fn a_menu_kills_no_session_it_is_not_sure_of(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-kill-unsure") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "kill-unsure", cx);
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let [(alpha, _), _] = both_known(&page, &running.node, cx);
    let kill = page.read_with(cx, |p, _| {
        let rows = p.row_menu(&alpha);
        let kill = rows.into_iter().find(|r| r.label.starts_with("Kill"));
        kill.and_then(|r| r.run).expect("the menu kills")
    });
    cx.update(|window, cx| {
        page.update(cx, |p, _| {
            let all = p.fleet.all.iter_mut();
            for s in all.filter(|s| s.name == "alpha") {
                s.created = None;
            }
        });
        kill(window, cx);
    });
    until(cx, "why alpha is not killed", |cx| {
        said(&shell, cx).starts_with("Could not kill alpha: its device has not said")
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Kill offered before the node said when alpha was made may meet another
/// with its id after a restart of tmux: once there is a time it is refused,
/// and offered anew it kills (ahjo-lcbo).
#[gpui::test]
fn a_kill_offered_before_its_session_had_a_time_is_refused(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-kill-untimed") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "kill-untimed", cx);
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let [(alpha, alpha_id), (beta, beta_id)] = both_known(&page, &running.node, cx);
    let ids = || tmux(&running, &["list-sessions", "-F", "#{session_id}"]);
    let kill = |p: &Terminals, key: &Key| {
        let rows = p.row_menu(key);
        let kill = rows.into_iter().find(|r| r.label.starts_with("Kill"));
        kill.and_then(|r| r.run).expect("the menu kills")
    };
    let untimed = |p: &mut Terminals| {
        let timed = p.fleet.all.clone();
        for s in &mut p.fleet.all {
            s.created = None;
        }
        timed
    };
    let timed = cx.update(|window, cx| {
        let (run, timed) = page.update(cx, |p, _| {
            let timed = untimed(p);
            let run = kill(p, &alpha);
            p.fleet.all = timed.clone();
            (run, timed)
        });
        run(window, cx);
        timed
    });
    until(cx, "why alpha is not killed", |cx| {
        said(&shell, cx)
            == "Could not kill alpha: its device has only now said when it started, try again"
    });
    assert_eq!(ids(), format!("{alpha_id}\n{beta_id}"));

    // Picked then, both are refused until they are picked again.
    let pick_both = |cx: &mut VisualTestContext| {
        for key in [&alpha, &beta] {
            let row: &'static str = Box::leak(format!("row-{}", key.text()).into_boxed_str());
            let row = cx.debug_bounds(row).expect("its row");
            cx.simulate_click(row.center(), Modifiers::control());
        }
    };
    let kill_picked = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let row = page.update(cx, |p, _| p.pick_menu().remove(0));
            row.run.expect("the menu kills")(window, cx);
        });
    };
    page.update(cx, |p, _| untimed(p));
    pick_both(cx);
    page.update(cx, |p, _| p.fleet.all = timed);
    kill_picked(cx);
    let why = "it was picked before its device said when it started, pick it again";
    until(cx, "why neither is killed", |cx| {
        said(&shell, cx) == format!("Killed 0 of 2 \u{2014} failed: alpha ({why}), beta ({why})")
    });
    assert_eq!(ids(), format!("{alpha_id}\n{beta_id}"));
    page.update(cx, |p, _| p.pick.clear());
    pick_both(cx);
    page.update(cx, |p, _| p.pick.keys.remove(&beta.text()));
    kill_picked(cx);
    until(cx, "alpha killed", |_| ids() == beta_id);

    // A device that never says when its sessions were made can still end one.
    cx.update(|window, cx| {
        let run = page.update(cx, |p, _| {
            untimed(p);
            kill(p, &beta)
        });
        run(window, cx);
    });
    until(cx, "beta killed", |cx| said(&shell, cx) == "Killed beta");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Nor does Edit name open for it: the name typed stays on offer until the
/// node has said (ahjo-8g52).
#[gpui::test]
fn a_refused_name_waits_for_its_session_to_be_known(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-rename-unsure") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "rename-unsure", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let [(alpha, _), _] = both_known(&page, &running.node, cx);
    refused_behind(&page, &running, &alpha, cx);
    let status = shell.read_with(cx, |s, cx| s.hub().read(cx).frame.read(cx).status.clone());
    let edit = status.and_then(|s| s.action).expect("Edit name").1;
    cx.update(|window, cx| {
        page.update(cx, |p, _| {
            for s in &mut p.fleet.all {
                s.created = None;
            }
        });
        edit(window, cx);
    });
    until(cx, "why the field stays shut", |cx| {
        said(&shell, cx).starts_with("Could not rename alpha to beta: its device has not said")
    });
    assert!(cx.debug_bounds("session-name-field").is_none());
    tmux(&running, &["new-window", "-d", "-t", "=alpha"]);
    both_known(&page, &running.node, cx);
    click(cx, "status-action".into());
    until(cx, "the name's field", |cx| {
        cx.debug_bounds("session-name-field").is_some()
    });
    let typed = page.read_with(cx, |p, cx| p.name_edit.read(cx).text(cx));
    assert_eq!(typed, "beta");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Kill on the rail's picked rows ends the sessions picked, not one that
/// took a picked one's name, and names one that is gone (ahjo-qkxz).
#[gpui::test]
fn a_pick_kills_the_sessions_picked(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-kill-picked") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "kill-picked", cx);
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let [(alpha, _), (beta, beta_id)] = both_known(&page, &running.node, cx);
    let kill = |cx: &mut VisualTestContext, picked: &[&Key], change: fn(&mut Terminals, &str)| {
        page.update(cx, |p, _| p.pick.clear());
        for key in picked {
            let row: &'static str = Box::leak(format!("row-{}", key.text()).into_boxed_str());
            let row = cx.debug_bounds(row).expect("its row");
            cx.simulate_click(row.center(), Modifiers::control());
        }
        cx.update(|window, cx| {
            let run = page.update(cx, |p, _| {
                let run = p.pick_menu().remove(0).run.expect("the menu kills");
                change(p, &running.node);
                run
            });
            run(window, cx);
        });
    };
    // Both gone from the list: neither is touched.
    let listed = page.read_with(cx, |p, _| p.fleet.all.clone());
    kill(cx, &[&alpha, &beta], |p, _| {
        for s in &mut p.fleet.all {
            s.created = Some(1);
        }
    });
    until(cx, "why neither is killed", |cx| {
        said(&shell, cx) == "Killed 0 of 2 \u{2014} failed: alpha (it is gone), beta (it is gone)"
    });

    page.update(cx, |p, cx| {
        p.fleet.all = listed;
        cx.notify();
    });
    cx.run_until_parked();
    kill(cx, &[&alpha], swap_names);
    until(cx, "one session killed", |_| {
        tmux(&running, &["list-sessions", "-F", "#{session_id}"])
            .lines()
            .count()
            == 1
    });
    let left = tmux(&running, &["list-sessions", "-F", "#{session_id}"]);
    assert_eq!(left, beta_id, "beta runs on");
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A relay run that could not be read may have a seat in any session, so
/// the list keeps them all and says which run (ahjo-cr70).
#[gpui::test]
fn tidy_keeps_every_session_while_a_run_could_not_be_read(cx: &mut TestAppContext) {
    let areas = AREAS_WITH_A_TORN_RUN;
    let Some(running) = start_areas("terminals-tidy-torn", false, false, areas, false, None) else {
        return;
    };
    let (_, cx, settings) = open_with_alpha(&running, "tidy-torn", cx);
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    both_known(&page, &running.node, cx);
    cx.update(|window, cx| page.update(cx, |p, cx| p.open_tidy(window, cx)));
    until(cx, "who sends to the sessions", |cx| {
        page.read_with(cx, |p, _| p.tidy_list.reads == 0)
    });
    page.read_with(cx, |p, _| {
        let run = format!(
            "relay run run_torn on {}: its last line is cut off",
            running.node
        );
        assert_eq!(p.tidy_list.failed, [run]);
        assert_eq!(
            p.tidy_list.senders.unread,
            std::slice::from_ref(&running.node)
        );
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Tidy kills the sessions it asked about, and leaves one alone that took
/// the name of one of them, saying so (ahjo-qkxz).
#[gpui::test]
fn tidy_kills_only_the_sessions_it_asked_about(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-tidy-moved") else {
        return;
    };
    let (shell, cx, settings) = open_with_alpha(&running, "tidy-moved", cx);
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    both_known(&page, &running.node, cx);
    cx.update(|_, cx| {
        page.update(cx, |p, cx| {
            // Neither is typed into, and both were quiet for days.
            p.settings.workspace.tabs[0].windows[0].sessions.clear();
            for s in &mut p.fleet.all {
                (s.last, s.active) = (Some(0), Some(false));
            }
            let tidy = p.tidy();
            p.tidy_list.selection = tidy.opening();
            p.tidy_list
                .selection
                .pick
                .keys
                .retain(|k, _| k.ends_with(":alpha"));
            let asked = tidy.to_end(&p.tidy_list.selection);
            assert_eq!(asked.len(), 1);
            swap_names(p, &running.node);
            p.end_tidy(&asked, cx);
            cx.notify();
        });
    });
    until(cx, "what was left alone", |cx| {
        said(&shell, cx) == "Killed 0 of 1 \u{2014} failed: alpha (it changed meanwhile)"
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A name refused as another is taken up is offered again once that one is
/// done (ahjo-8g52).
#[gpui::test]
fn a_name_refused_beside_one_taken_up_is_offered_after_it(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-rename-refused-both") else {
        return;
    };
    let (_, cx, settings) = open_with_alpha(&running, "rename-refused-both", cx);
    cx.update(|window, _| window.activate_window());
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    let named = |name: &str| Key {
        node: running.node.clone(),
        user: String::new(),
        name: name.into(),
    };
    let typed =
        |cx: &mut VisualTestContext| page.read_with(cx, |p, cx| p.name_edit.read(cx).text(cx));
    refused_behind(&page, &running, &named("alpha"), cx);
    rename_from_menu(&page, &named("beta"), true, cx);
    cx.simulate_input("al:pha");
    click(cx, "status-action".into());
    until(cx, "alpha's name taken up", |cx| typed(cx) == "beta");
    commit_name(&page, "fine", cx);
    until(cx, "alpha renamed fine", |cx| {
        page.read_with(cx, |p, _| {
            p.renames.is_empty() && p.fleet.session(&named("fine")).is_some()
        }) && cx.debug_bounds("session-name-field").is_none()
    });
    click(cx, "status-action".into());
    until(cx, "beta's name taken up", |cx| {
        cx.debug_bounds("session-name-field").is_some()
    });
    assert_eq!(typed(cx), "al:pha");
    commit_name(&page, "good", cx);
    until(cx, "beta renamed good", |cx| {
        page.read_with(cx, |p, _| {
            let has = |name: &str| p.fleet.session(&named(name)).is_some();
            has("good") && has("fine")
        })
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A narrow window's head keeps the session's whole name: Send, which its
/// menu has too, gives way first.
#[gpui::test]
fn a_narrow_window_keeps_its_sessions_name(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-narrow-head") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "narrow-head", cx);
    let full = px(1440.);
    cx.simulate_resize(gpui::size(full, px(900.)));
    until(cx, "Send beside the name", |cx| {
        cx.debug_bounds("window-send-0").is_some()
    });
    let whole = cx.debug_bounds("tag-0-alpha").unwrap().size.width;
    let mut app = full;
    for (width, send) in [(px(250.), true), (px(180.), false)] {
        // What stands beside the window narrows with the app too.
        for _ in 0..8 {
            app = app - ahjo_testkit::app::held_still(cx, "window-0").size.width + width;
            cx.simulate_resize(gpui::size(app, px(900.)));
        }
        until(cx, "the head at its new width", |cx| {
            cx.debug_bounds("window-send-0").is_some() == send
                && cx
                    .debug_bounds("window-0")
                    .is_some_and(|w| (w.size.width - width).abs() < px(2.))
        });
        let tag = cx.debug_bounds("tag-0-alpha").unwrap().size.width;
        assert!(tag >= whole - px(1.), "{tag:?} of {whole:?} at {width:?}");
    }
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Mouse-aware harnesses should get a click, but neither end of a text drag.
fn harness_selection(cx: &mut TestAppContext, name: &str) {
    let Some(running) = start("terminals-harness-copy") else {
        return;
    };
    let executable = running.fixture.join(name);
    let test_binary = std::env::current_exe().unwrap();
    std::fs::hard_link(&test_binary, &executable)
        .or_else(|_| std::fs::copy(&test_binary, &executable).map(|_| ()))
        .unwrap();
    let received = running.fixture.join("input");
    let (_shell, cx, settings) = open_with_alpha(&running, "harness-copy", cx);
    let launch = format!(
        "stty raw -echo; exec env AHJO_TEST_MOUSE=1 AHJO_TEST_TERMINAL_INPUT='{}' '{}' --exact terminal_input_fixture --nocapture",
        received.display(),
        executable.display()
    );
    tmux(&running, &["send-keys", "-t", "alpha", &launch, "Enter"]);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(cx, "mouse-aware foreground program", |cx| {
        shown(cx).contains("second")
            && page.read_with(cx, |p, _| {
                let at = p.slot_pane(0).unwrap();
                p.fleet.session_of_pane(&at.node, at.pane).is_some_and(|s| {
                    s.panes
                        .iter()
                        .any(|pane| pane.id == at.pane && pane.command.as_deref() == Some(name))
                })
            })
    });
    let geo = page.read_with(cx, |p, _| p.geo.borrow()[0]);
    let cell = geo.cell.unwrap();
    let pos = |x: f32, y: f32| {
        geo.origin.unwrap() + gpui::point(cell.width * (x + 0.2), cell.height * (y + 0.2))
    };
    let wrapped = ("ensimmäinen".chars().count() + 500 - 1) / geo.cols;
    assert!(wrapped > 0);
    let (a, b) = (pos(0., 0.), pos(6., (wrapped + 1) as f32));
    let drag = |cx: &mut VisualTestContext, mods| {
        cx.simulate_mouse_down(a, gpui::MouseButton::Left, mods);
        cx.simulate_mouse_move(b, gpui::MouseButton::Left, mods);
        cx.simulate_mouse_up(b, gpui::MouseButton::Left, mods);
    };
    for mods in [
        Modifiers::none(),
        Modifiers {
            shift: true,
            ..Default::default()
        },
    ] {
        cx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
        drag(cx, mods);
        assert_eq!(
            cx.read_from_clipboard()
                .and_then(|c| c.text())
                .unwrap()
                .replace("\r\n", "\n"),
            format!("ensimmäinen{}\nsecond", "x".repeat(500))
        );
    }
    // A lost release (e.g. the app lost focus) is not another click.
    cx.simulate_mouse_down(a, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(a, None, Modifiers::none());
    cx.simulate_click(a, Modifiers::none());
    cx.simulate_event(gpui::ScrollEvent {
        position: a,
        delta: gpui::ScrollDelta::Lines(gpui::point(0., 1.)),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    drag(
        cx,
        Modifiers {
            alt: true,
            ..Default::default()
        },
    );
    until(cx, "modified drag reached program", |_| {
        std::fs::read(&received).is_ok_and(|b| b.ends_with(b"m") && b.len() > 20)
    });
    // A press let go outside the terminals, whichever button, is let go
    // for the program too.
    for button in [gpui::MouseButton::Middle, gpui::MouseButton::Right] {
        cx.simulate_mouse_down(a, button, Modifiers::none());
        let outside = gpui::point(gpui::px(2.), gpui::px(2.));
        cx.simulate_mouse_up(outside, button, Modifiers::none());
        assert_eq!(page.read_with(cx, |p, _| p.mouse_down_in), None);
    }
    until(cx, "both releases reached the program", |_| {
        std::fs::read_to_string(&received).is_ok_and(|b| b.contains("\x1b[<2;1;1m"))
    });
    let row = wrapped + 2;
    let wheel = "\x1b[<64;1;1M".repeat(3);
    assert_eq!(
        std::fs::read_to_string(&received).unwrap(),
        format!(
            "\x1b[<0;1;1M\x1b[<0;1;1m{wheel}\x1b[<8;1;1M\x1b[<40;7;{row}M\x1b[<8;7;{row}m\x1b[<1;1;1M\x1b[<1;1;1m\x1b[<2;1;1M\x1b[<2;1;1m"
        )
    );
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn freehand_selection(cx: &mut TestAppContext) {
    harness_selection(cx, "freehand");
}
#[gpui::test]
fn grok_selection(cx: &mut TestAppContext) {
    harness_selection(cx, "grok");
}

/// Child process for wheel and mouse journeys: record input like a terminal
/// application that owns its transcript on the alternate screen.
#[test]
fn terminal_input_fixture() {
    use std::io::{Read, Write};
    let Some(path) = std::env::var_os("AHJO_TEST_TERMINAL_INPUT") else {
        return;
    };
    let mut out = std::io::stdout().lock();
    if std::env::var_os("AHJO_TEST_MOUSE").is_some() {
        write!(
            out,
            "\x1b[?1049h\x1b[?1002h\x1b[?1006h\x1b[Hensimmäinen{}\r\nsecond",
            "x".repeat(500)
        )
        .unwrap();
    } else {
        out.write_all(b"\x1b[?1049h\x1b[?1007hCodex ready").unwrap();
        // Once the test asks, a panel hides the cursor, and then an editor
        // opens, for which Codex turns alternate scroll off.
        let folder = std::path::Path::new(&path).parent().unwrap().to_path_buf();
        std::thread::spawn(move || {
            for (stage, modes) in [("panel", "\x1b[?25l"), ("editor", "\x1b[?1007l\x1b[?25h")] {
                while !folder.join(stage).exists() {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                let mut out = std::io::stdout().lock();
                out.write_all(modes.as_bytes()).unwrap();
                out.flush().unwrap();
            }
        });
    }
    out.flush().unwrap();
    drop(out);
    let mut file = std::fs::File::create(path).unwrap();
    let mut input = std::io::stdin().lock();
    let mut bytes = [0; 256];
    while let Ok(count) = input.read(&mut bytes) {
        if count == 0 {
            break;
        }
        file.write_all(&bytes[..count]).unwrap();
        file.flush().unwrap();
    }
}

/// An alternate-screen program that records its terminal input, with the
/// foreground executable named as the real harness is named by tmux.
fn wheel_codex(cx: &mut TestAppContext, before_attach: bool) {
    let Some(running) = start("terminals-codex-wheel") else {
        return;
    };
    let executable = running.fixture.join("codex");
    let test_binary = std::env::current_exe().unwrap();
    std::fs::hard_link(&test_binary, &executable)
        .or_else(|_| std::fs::copy(&test_binary, &executable).map(|_| ()))
        .unwrap();
    let received = running.fixture.join("input");
    let launch = format!(
        "stty raw -echo; exec env AHJO_TEST_TERMINAL_INPUT='{}' '{}' --exact terminal_input_fixture --nocapture",
        received.display(),
        executable.display()
    );
    if before_attach {
        tmux(&running, &["send-keys", "-t", "alpha", &launch, "Enter"]);
    }
    let (_shell, cx, settings) = open_with_alpha(&running, "codex-wheel", cx);
    if !before_attach {
        tmux(&running, &["send-keys", "-t", "alpha", &launch, "Enter"]);
    }
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    until(
        cx,
        "the foreground pane is Codex on the alternate screen",
        |cx| {
            page.read_with(cx, |p, _| {
                let Some(at) = p.slot_pane(0) else {
                    return false;
                };
                let command = p
                    .fleet
                    .session_of_pane(&at.node, at.pane)
                    .and_then(|s| s.panes.iter().find(|pane| pane.id == at.pane))
                    .and_then(|pane| pane.command.as_deref());
                command == Some("codex")
                    && p.fleet.screen(&at.node, at.pane).is_some_and(|s| {
                        s.lock()
                            .mode()
                            .contains(alacritty_terminal::term::TermMode::ALT_SCREEN)
                    })
            })
        },
    );
    let geo = page.read_with(cx, |p, _| p.geo.borrow()[0]);
    let cell = geo.cell.unwrap();
    let wheel = |cx: &mut VisualTestContext, row: usize, y| {
        cx.simulate_event(gpui::ScrollEvent {
            position: geo.origin.unwrap()
                + gpui::point(cell.width * 4.5, cell.height * (row as f32 + 0.5)),
            delta: gpui::ScrollDelta::Lines(gpui::point(0., y)),
            modifiers: Modifiers::none(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
    };
    let mut want = Vec::new();
    let mut got = |cx: &mut VisualTestContext, what: &str, report: &str, n: usize| {
        want.extend(report.repeat(n).into_bytes());
        until(cx, what, |_| {
            std::fs::read(&received).is_ok_and(|b| b == want)
        });
    };
    // A notch is three lines of gpui's, and nine of a terminal's.
    wheel(cx, 8, 3.);
    got(cx, "a notch up scrolls by lines", "\x1b[<64;5;2M", 9);
    wheel(cx, 8, -3.);
    got(cx, "a notch down", "\x1b[<65;5;2M", 9);
    // Over the composer, on the last rows, it scrolls the transcript too.
    wheel(cx, geo.rows - 1, 3.);
    got(cx, "a notch over the composer", "\x1b[<64;5;2M", 9);
    // A touchpad's small steps add up to single lines.
    for _ in 0..4 {
        wheel(cx, 8, 0.125);
    }
    got(cx, "small steps", "\x1b[<64;5;2M", 1);
    // A wheel set to a whole screen sends a huge step.
    wheel(cx, 8, -1e9);
    got(cx, "a huge step", "\x1b[<65;5;2M", 27);
    // A panel in the composer's place hides the cursor: the pointer says
    // what is scrolled.
    let stage = |cx: &mut VisualTestContext, name: &str, off| {
        std::fs::write(running.fixture.join(name), "").unwrap();
        until(cx, name, |cx| {
            page.read_with(cx, |p, _| {
                let at = p.slot_pane(0).unwrap();
                let screen = p.fleet.screen(&at.node, at.pane).unwrap();
                let mode = screen.lock().mode();
                !mode.contains(off)
            })
        });
    };
    use alacritty_terminal::term::TermMode;
    stage(cx, "panel", TermMode::SHOW_CURSOR);
    wheel(cx, 8, -3.);
    got(cx, "a notch over a panel", "\x1b[<65;5;9M", 9);
    // An editor Codex opens in its pane would take reports as typed text.
    // The key after the notch is all that comes.
    stage(cx, "editor", TermMode::ALTERNATE_SCROLL);
    wheel(cx, 8, -3.);
    cx.simulate_keystrokes("x");
    got(cx, "a key after a notch over an editor", "x", 1);
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

#[gpui::test]
fn wheel_reaches_codex_started_before_attachment(cx: &mut TestAppContext) {
    wheel_codex(cx, true);
}

#[gpui::test]
fn wheel_reaches_codex_started_after_attachment(cx: &mut TestAppContext) {
    wheel_codex(cx, false);
}

/// A window's head: + starts a new session in it under a tag of its own,
/// which Escape takes back; its menu's Split opens beside its row and
/// splits; a double-click on the head fills the tab with the window and
/// another gives the room back; × closes it.
#[gpui::test]
fn a_window_head_starts_splits_maximizes_and_closes(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-window-head") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "window-head", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let windows = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| p.settings.workspace.windows().len())
    };

    click(cx, "window-new-session-0".into());
    until(cx, "the new session's tag and launcher", |cx| {
        cx.debug_bounds("new-session-tag-0").is_some() && cx.debug_bounds("launch-0").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "alpha back", |cx| {
        cx.debug_bounds("new-session-tag-0").is_none() && !shown(cx).trim().is_empty()
    });

    // Split › Right, from the head's menu: the sub-menu beside its row.
    let head = cx.debug_bounds("window-head-0").expect("the head");
    let at = head.right_center() - point(px(200.), px(0.));
    cx.simulate_mouse_down(at, gpui::MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, gpui::MouseButton::Right, Modifiers::none());
    until(cx, "the window's menu", |cx| {
        cx.debug_bounds("menu-label-Split").is_some()
    });
    let split = cx.debug_bounds("menu-label-Split").unwrap();
    cx.simulate_mouse_move(split.center(), None, Modifiers::none());
    until(cx, "Split's sub-menu", |cx| {
        cx.debug_bounds("menu-label-Right").is_some()
    });
    let right = cx.debug_bounds("menu-label-Right").unwrap();
    assert!(right.left() >= split.right(), "beside its row, not over it");
    assert!(
        cx.debug_bounds("menu-label-Split").is_some(),
        "its menu stays"
    );
    cx.simulate_click(right.center(), Modifiers::none());
    until(cx, "two windows", |cx| {
        windows(cx) == 2 && cx.debug_bounds("window-1").is_some()
    });

    // The keyboard opens the focused window's menu under its head, and a
    // row's letter runs it: on alpha's window, N starts a new session there.
    let body = cx
        .debug_bounds("window-0")
        .expect("alpha's window")
        .center();
    cx.simulate_click(body, Modifiers::none());
    until(cx, "alpha's window in focus", |cx| {
        page.read_with(cx, |p, _| p.settings.workspace.focus) == 0
    });
    let head = cx.debug_bounds("window-head-0").expect("alpha's head");
    cx.simulate_keystrokes("ctrl-shift-e");
    until(cx, "the focused window's menu", |cx| {
        cx.debug_bounds("menu-label-New session here").is_some()
    });
    let menu = cx.debug_bounds("popup").expect("in a popup");
    assert!(
        (menu.top() - head.bottom()).abs() <= px(1.) && menu.left() < head.right(),
        "{menu:?} under {head:?}"
    );
    assert!(cx.debug_bounds("new-session-tag-0").is_none());
    cx.simulate_keystrokes("n");
    until(cx, "N's new session in alpha's window", |cx| {
        cx.debug_bounds("new-session-tag-0").is_some() && cx.debug_bounds("launch-0").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "alpha back", |cx| {
        cx.debug_bounds("new-session-tag-0").is_none() && !shown(cx).trim().is_empty()
    });

    // A double-click on alpha's head fills the tab; another gives it back.
    let double = |cx: &mut VisualTestContext| {
        let at = cx.debug_bounds("window-head-0").unwrap().right_center() - point(px(240.), px(0.));
        for click_count in [1, 2] {
            cx.simulate_event(gpui::MouseDownEvent {
                button: gpui::MouseButton::Left,
                position: at,
                modifiers: Modifiers::none(),
                click_count,
                first_mouse: false,
            });
            cx.simulate_event(gpui::MouseUpEvent {
                button: gpui::MouseButton::Left,
                position: at,
                modifiers: Modifiers::none(),
                click_count,
            });
        }
    };
    double(cx);
    until(cx, "alpha filling the tab", |cx| {
        cx.debug_bounds("window-1").is_none()
    });
    double(cx);
    until(cx, "both windows again", |cx| {
        cx.debug_bounds("window-1").is_some()
    });

    click(cx, "window-close-1".into());
    until(cx, "one window", |cx| windows(cx) == 1);
    assert!(
        cx.debug_bounds("window-close-0").is_none(),
        "a tab keeps one window"
    );
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// Words in the rail's filter: Enter peeks at the row drawn first, and Up
/// and Down choose another row for it, shown on its fill.
#[gpui::test]
fn enter_in_the_rail_filter_peeks_at_the_row_its_arrows_chose(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-rail-filter") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "rail-filter", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let peeked = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| p.peek.as_ref().map(|k| k.key.name.clone()))
    };
    let filter = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            page.update(cx, |p, cx| {
                ahjo_app_kit::widgets::field::focus(&p.rail_search, window, cx)
            })
        });
        cx.simulate_input("a");
        until(cx, "both rows found", |cx| {
            page.read_with(cx, |p, _| p.rail_shown.len() == 2)
        });
    };
    filter(cx);
    let first = page.read_with(cx, |p, _| p.rail_shown[0].name.clone());
    cx.simulate_keystrokes("enter");
    until(cx, "the first row peeked", |cx| {
        peeked(cx) == Some(first.clone())
    });
    cx.simulate_keystrokes("shift-escape");
    until(cx, "the peek gone", |cx| peeked(cx).is_none());

    filter(cx);
    let second = page.read_with(cx, |p, _| p.rail_shown[1].name.clone());
    cx.simulate_keystrokes("down");
    until(cx, "the second row chosen", |cx| {
        page.read_with(cx, |p, _| p.rail_chosen().map(|k| k.name)) == Some(second.clone())
    });
    cx.simulate_keystrokes("enter");
    until(cx, "the chosen row peeked", |cx| {
        peeked(cx) == Some(second.clone())
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A click on a node's line folds its sessions away and is remembered; a
/// search looks into the folded node, and a second click opens it.
#[gpui::test]
fn a_node_folds_its_sessions_away(cx: &mut TestAppContext) {
    let Some(running) = start("terminals-node-fold") else {
        return;
    };
    let (_shell, cx, settings) = open_with_alpha(&running, "node-fold", cx);
    let page = PAGE.with(|p| p.borrow().clone()).unwrap();
    let rows = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| p.rail_shown.len());
    until(cx, "the rows", |cx| rows(cx) > 0);
    let all = rows(cx);
    let node = page.read_with(cx, |p, _| p.rail_shown[0].node.clone());
    // debug_bounds takes a selector that lives as long as the program.
    let line: &'static str = Box::leak(format!("node-{node}").into_boxed_str());
    let click = |cx: &mut VisualTestContext| {
        let at = cx.debug_bounds(line).expect("the node's line").center();
        cx.simulate_click(at, gpui::Modifiers::default());
    };
    click(cx);
    until(cx, "the rows folded away", |cx| rows(cx) == 0);
    let kept = page.read_with(cx, |p, _| p.settings.collapsed_groups.clone());
    assert_eq!(kept, [format!("{node}::")]);

    until(cx, "the fold in the settings file", |cx| {
        cx.executor().advance_clock(Duration::from_millis(300));
        std::fs::read_to_string(&settings).is_ok_and(|text| text.contains(&kept[0]))
    });

    // What a session asks shows on the line it is folded under.
    let beta = Key {
        node: node.clone(),
        user: String::new(),
        name: "beta".into(),
    };
    let id = page.read_with(cx, |p, _| p.fleet.session(&beta).unwrap().id.clone());
    let url = format!(
        "{}/api/agent/event?session=%24{}&event=needs-input",
        running.url,
        &id[1..]
    );
    let asks: &'static str = Box::leak(format!("asks-{}", beta.text()).into_boxed_str());
    assert!(cx.debug_bounds(asks).is_none());
    ahjo_node_kit::hook::report(&[url, "{\"message\":\"May I?\"}".into()]);
    until(cx, "the question on the folded line", |cx| {
        cx.debug_bounds(asks).is_some()
    });

    let search = |cx: &mut VisualTestContext, words: &str| {
        let words = words.to_string();
        page.update(cx, |p, cx| {
            p.rail_search.update(cx, |f, cx| {
                f.text = words;
                cx.notify();
            });
            cx.notify();
        });
    };
    search(cx, "a");
    until(cx, "a search to look inside", |cx| rows(cx) > 0);
    click(cx);
    let after = page.read_with(cx, |p, _| p.settings.collapsed_groups.clone());
    assert_eq!(after, kept, "a click while searching folds nothing");
    search(cx, "");
    until(cx, "it folded again", |cx| rows(cx) == 0);

    click(cx);
    until(cx, "the rows back", |cx| rows(cx) == all);
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// At first contact, with no reading kept, Claude's number is in its row
/// while agy still reads (ahjo-2ig7).
#[gpui::test]
fn a_slow_provider_holds_up_no_other_at_first_contact(cx: &mut TestAppContext) {
    let home = ahjo_testkit::fresh_dir("quota-ui");
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    std::fs::write(
        home.join(".claude/.credentials.json"),
        r#"{"claudeAiOauth":{"accessToken":"fake"}}"#,
    )
    .unwrap();
    ahjo_testkit::tmux::write_script(
        &home.join("curl"),
        "#!/bin/sh\nwhile IFS= read -r l; do :; done\nprintf '%s\\n200 ' '{\"seven_day\":{\"utilization\":92.0}}'\n",
    );
    // agy answers once the test has seen Claude's number.
    let go = home.join("go");
    ahjo_testkit::tmux::write_script(
        &home.join("agy-account"),
        format!(
            "#!/bin/sh\nn=0\nwhile [ ! -e '{}' ]; do n=$((n+1)); [ $n -lt 1200 ] || exit 5; /bin/sleep 0.05; done\n\
             echo '{{\"accounts\":[{{\"name\":\"main\",\"left\":71,\"at\":123}}]}}'\n",
            go.display()
        ),
    );
    let Some(running) = start_areas(
        "terminals-quota",
        false,
        false,
        AREAS,
        false,
        Some(home.clone()),
    ) else {
        return;
    };
    let (_shell, cx, _settings) = open_with_alpha(&running, "quota", cx);
    let page = PAGE.with(|p| p.borrow().clone()).expect("the page");
    // Each row: its provider, the week left in it, and whether it reads.
    let rows = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| {
            (p.quota.rows.iter())
                .map(|r| {
                    let left = r.quota.week.map(|w| w.left as i64);
                    (r.quota.harness.clone(), left, r.reading)
                })
                .collect::<Vec<_>>()
        })
    };
    until(cx, "Claude's number while agy reads", |cx| {
        rows(cx)
            == [
                ("claude".into(), Some(8), false),
                ("agy".into(), None, true),
            ]
    });
    std::fs::write(&go, "").unwrap();
    until(cx, "agy's number", |cx| {
        rows(cx)[1] == ("agy".into(), Some(71), false)
    });
    let _ = std::fs::remove_dir_all(home);
}
