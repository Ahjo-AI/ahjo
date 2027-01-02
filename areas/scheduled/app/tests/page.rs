//! The Scheduled page opens in the app against a real node (terminals and
//! scheduled over a scratch tmux, started through the testkit) and lists a
//! prompt made through the CLI and a prompt migrated from disk. It offers the
//! sessions the Sessions page publishes. Linux and macOS only; skips without tmux
//! unless `AHJO_REQUIRE_TMUX=1`.
#![cfg(unix)]

use ahjo_testkit::app::{Door, Served, Started, Way, bounds, click, right_click, serve, until};

use ahjo_app_kit::Host;
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_shell::Shell;
use ahjo_node_kit::{Listing, cli};
use ahjo_terminals_contract::{FocusedSession, Session, SessionList};
use ahjo_testkit::node::Node;
use ahjo_testkit::tmux::{Server, eventually, session_text};
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use serde_json::json;

mod toy_files;
use toy_files::{Asked, press_link, toy_files};

const AREAS: &[Listing] = &[ahjo_terminals::LISTING, ahjo_scheduled::LISTING];

/// A running node, on its own thread and runtime.
struct Fixture {
    /// The prompt the CLI scheduled.
    prompt: String,
    /// The stand-in sessions, on a node that has them ([`start_slow`]).
    fakes: Option<std::sync::Arc<ahjo_testkit::sessions::FakeSessions>>,
}

/// The minutes between sends of the prompts the tests know by their bands. A
/// day is a band when more than `LISTED_A_DAY` (12) of its sends are still to
/// come, so with now at 12:xx ([`midday`]) an hourly prompt's day is none.
const OFTEN: &str = "30";

/// Puts now at 12:xx in this process's zone, a whole-hour one, so today, the
/// last day the week shows on a Sunday, has eleven hours and more to come
/// whenever the tests run (ahjo-qbuq).
fn midday() {
    let hour = jiff::Timestamp::now()
        .to_zoned(jiff::tz::TimeZone::UTC)
        .hour();
    // An `Etc/GMT` name's sign is the reverse of its offset.
    let zone = match 12 - hour {
        0 => "Etc/GMT".to_owned(),
        east if east > 0 => format!("Etc/GMT-{east}"),
        west => format!("Etc/GMT+{}", -west),
    };
    // SAFETY: called before the test starts a thread or reads the zone; each
    // test is a process of its own.
    unsafe { std::env::set_var("TZ", zone) };
}

/// A node with a session `alpha` and one prompt made through the CLI.
fn start() -> Option<Served<Fixture>> {
    midday();
    let tmux = Server::start_in("scheduled-page")?;
    Some(serve(move || async move {
        tmux.new_session("alpha", 100, 30);
        tmux.new_session("beta", 100, 30);
        let prompts = tmux.dir().join("scheduled-prompts");
        std::fs::create_dir(&prompts).unwrap();
        std::fs::write(
            prompts.join("tsk_existing.json"),
            r#"{"id":"tsk_existing","name":"Existing prompt","prompt":"echo old",
                "targets":[{"sessionName":"alpha"}],
                "schedule":{"type":"interval","everyMinutes":10,"timezone":"UTC"},
                "enabled":true,"paused":true,"createdAt":"2026-06-27T14:00:00Z",
                "updatedAt":"2026-06-27T14:00:00Z"}"#,
        )
        .unwrap();
        let config = format!(
            "[terminals]\nsocket = {:?}\n[scheduled]\ndir = {prompts:?}\n",
            tmux.socket_path()
        );
        let node = Node::start(AREAS, &config).await.expect("a node");
        let sessions = node.sessions();
        eventually("alpha's pane read", || {
            session_text(sessions.as_ref(), "alpha")?
                .contains('$')
                .then_some(())
        })
        .await;
        let args: Vec<String> = [
            "create",
            "--name",
            "nudge",
            "--prompt",
            "echo hi",
            "--sessions",
            "alpha",
            "--every",
            OFTEN,
            "--node",
            &node.url(),
        ]
        .map(String::from)
        .to_vec();
        let code = cli::run("scheduled", &args, &mut Vec::new())
            .await
            .expect("the CLI ran");
        assert_eq!(code, 0, "the CLI made the prompt");
        let listed = node.call("scheduled_list", json!({})).await.expect("list");
        let id = listed["scheduled_prompts"]
            .as_array()
            .unwrap()
            .iter()
            .find(|prompt| prompt["name"] == "nudge")
            .expect("the CLI scheduled a prompt")["id"]
            .as_str()
            .expect("its id")
            .to_owned();
        Started::new(
            node,
            Fixture {
                prompt: id,
                fakes: None,
            },
        )
        .then(move || drop(tmux))
    }))
}

/// The point at `hour:minute` (plus a minute, inside its step) on the
/// week's hours, at `x`: where the hour rules put that time, once they hold
/// still ([`still`]).
fn at_time(
    cx: &mut VisualTestContext,
    x: gpui::Pixels,
    hour: u8,
    minute: u8,
) -> gpui::Point<gpui::Pixels> {
    let [top, next] = still(cx, [&rule(hour), &rule(hour + 1)]);
    gpui::point(x, between(top, next, minute))
}

/// Where a drag of the send drawn with `send` starts, and the point at
/// `hour:minute` on its day it goes to, both read from one settled frame.
fn send_to(
    cx: &mut VisualTestContext,
    send: &str,
    hour: u8,
    minute: u8,
) -> (gpui::Point<gpui::Pixels>, gpui::Point<gpui::Pixels>) {
    let [send, top, next] = still(cx, [send, &rule(hour), &rule(hour + 1)]);
    let from = send.center();
    (from, gpui::point(from.x, between(top, next, minute)))
}

fn rule(hour: u8) -> String {
    format!("calendar-rule-{hour}")
}

/// The height `minute` (plus one) past the hour whose rule is `top`.
fn between(
    top: gpui::Bounds<gpui::Pixels>,
    next: gpui::Bounds<gpui::Pixels>,
    minute: u8,
) -> gpui::Pixels {
    let (top, next) = (top.origin.y, next.origin.y);
    top + (next - top) * ((minute as f32 + 1.) / 60.)
}

/// Where each element drawn with `selectors` is, once all are on screen
/// and stand in the same place over two frames. The week draws its first
/// frame with its hours at their least height, before it knows its room,
/// and the next at the room's: a point read from the first lands at
/// another time once the drag draws the second.
fn still<const N: usize>(
    cx: &mut VisualTestContext,
    selectors: [&str; N],
) -> [gpui::Bounds<gpui::Pixels>; N] {
    let mut was = None;
    let mut held = 0;
    until(cx, &format!("{selectors:?} holding still"), |cx| {
        let now: Option<Vec<_>> = selectors.iter().map(|s| bounds(cx, s)).collect();
        held = match now.is_some() && std::mem::replace(&mut was, now) == was {
            true => held + 1,
            false => 0,
        };
        held >= 2
    });
    was.expect("on screen").try_into().expect("one each")
}

/// A drag with the primary button from `from` to `to`, dropped there.
fn drag(
    cx: &mut VisualTestContext,
    from: gpui::Point<gpui::Pixels>,
    to: gpui::Point<gpui::Pixels>,
) {
    cx.simulate_mouse_down(from, gpui::MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        gpui::point(from.x, from.y + gpui::px(6.)),
        gpui::MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

fn cli_call(url: &str, args: &[&str]) -> serde_json::Value {
    let mut args: Vec<String> = args.iter().map(|s| (*s).to_string()).collect();
    args.extend(["--node".into(), url.into(), "--json".into()]);
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move {
                let mut output = Vec::new();
                assert_eq!(cli::run("scheduled", &args, &mut output).await.unwrap(), 0);
                serde_json::from_slice(&output).unwrap()
            })
    })
    .join()
    .unwrap()
}

/// The app against `running`'s node, on the Operations page.
fn open_page<'a>(
    cx: &'a mut TestAppContext,
    running: &Served<Fixture>,
    name: &str,
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    open_pages(cx, running, name, &[ahjo_scheduled_app::build])
}

/// The same beside the toy Files page, when `pages` names it too.
fn open_pages<'a>(
    cx: &'a mut TestAppContext,
    running: &Served<Fixture>,
    name: &str,
    pages: &'static [ahjo_app_kit::Build],
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    open_on(cx, running, name, pages, "scheduled")
}

/// The same, on the page `first`.
fn open_on<'a>(
    cx: &'a mut TestAppContext,
    running: &Served<Fixture>,
    name: &str,
    pages: &'static [ahjo_app_kit::Build],
    first: &str,
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    open_at(cx, &running.url, name, pages, first)
}

/// The same, with the node at `url`.
fn open_at<'a>(
    cx: &'a mut TestAppContext,
    url: &str,
    name: &str,
    pages: &'static [ahjo_app_kit::Build],
    first: &str,
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    let settings = settings_dir(name).join("app.json");
    std::fs::create_dir_all(settings_dir(name)).expect("a folder");
    // The node and the link run on their own threads.
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, path) = (url.to_owned(), settings.clone());
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(pages, Some(url), Some(path), window, cx)
    });
    until(cx, "the link to open", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    until(cx, "the first page to show", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some(first)
    });
    (shell, cx)
}

/// Where the app run `name` keeps its settings.
fn settings_dir(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("ahjo-scheduled-page-{name}-{}", std::process::id()))
}

/// The two scratch tmux sessions, published as the Sessions page does.
fn publish_sessions(shell: &Entity<Shell>, node: &str, cx: &mut VisualTestContext) {
    focus_session(shell, node, None, cx);
}

/// The same, with the terminal of `focused` in front.
fn focus_session(
    shell: &Entity<Shell>,
    node: &str,
    focused: Option<&str>,
    cx: &mut VisualTestContext,
) {
    shell.update(cx, |s, cx| {
        let list = SessionList {
            sessions: ["alpha", "beta"]
                .into_iter()
                .map(|name| Session {
                    node: node.to_string(),
                    name: name.into(),
                    ..Session::default()
                })
                .collect(),
            focused: focused.map(|name| FocusedSession {
                node: node.to_string(),
                user: String::new(),
                name: name.into(),
            }),
        };
        let terminals = Host::new(s.hub()).for_page("sessions", &[]);
        terminals.publish(list, cx).expect("one publisher");
    });
}

/// The prompts the node lists, through the CLI.
fn listed(url: &str) -> Vec<serde_json::Value> {
    cli_call(url, &["list"])["scheduled_prompts"]
        .as_array()
        .unwrap()
        .clone()
}

/// A secondary press offers the acts of what it lands on, by pointer or
/// by letter: on a prompt's band its acts, opening nothing under it; on a
/// day's head and on an empty time, a new prompt there.
#[gpui::test]
fn a_secondary_press_offers_the_acts_of_what_it_is_on(cx: &mut TestAppContext) {
    let Some(running) = start() else {
        assert!(
            std::env::var_os("AHJO_REQUIRE_TMUX").is_none(),
            "AHJO_REQUIRE_TMUX is set but tmux did not start"
        );
        return;
    };
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    let (shell, cx) = open_page(cx, &running, "menus");
    publish_sessions(&shell, &running.id, cx);
    let band = leak(format!("band-{}", running.prompt));
    until(cx, "the prompt's band", |cx| {
        cx.debug_bounds(band).is_some()
    });

    // On the band: the prompt's acts, and nothing opened under the menu.
    right_click(cx, band);
    until(cx, "the prompt's menu", |cx| {
        cx.debug_bounds("menu-label-Edit").is_some()
    });
    assert!(cx.debug_bounds("scheduled-prompt").is_none(), "no editor");
    assert!(cx.debug_bounds("card-title-nudge").is_none(), "no card");
    // P is its Pause.
    cx.simulate_keystrokes("p");
    until(cx, "paused on the node", |_| {
        listed(&running.url)
            .iter()
            .any(|p| p["id"] == running.prompt.as_str() && p["paused"] == true)
    });
    assert!(
        cx.debug_bounds("menu-label-Edit").is_none(),
        "the menu went"
    );

    // Next week, so its times are still to come.
    let today = jiff::Zoned::now()
        .with_time_zone(jiff::tz::TimeZone::system())
        .date();
    let back = i64::from(today.weekday().to_monday_zero_offset());
    let sunday = today
        .checked_add(jiff::Span::new().days(13 - back))
        .unwrap();
    click(cx, "operations-on");
    let head = leak(format!("calendar-day-{sunday}"));
    until(cx, "next Sunday's head", |cx| {
        cx.debug_bounds(head).is_some()
    });

    // Each new prompt the menus make is sent to alpha and saved; what the
    // node then holds says when it is sent.
    let save_as = |cx: &mut VisualTestContext, words: &str| -> jiff::Zoned {
        click(cx, "scheduled-send-to");
        cx.simulate_input("alpha");
        let alpha = leak(format!("send-to-{}|:alpha", running.id));
        until(cx, "alpha found", |cx| cx.debug_bounds(alpha).is_some());
        click(cx, alpha);
        click(cx, "scheduled-prompt");
        cx.simulate_input(words);
        click(cx, "form-save");
        until(cx, "saved", |cx| {
            cx.debug_bounds("scheduled-prompt").is_none()
        });
        let made = listed(&running.url)
            .into_iter()
            .find(|p| p["name"] == words)
            .unwrap_or_else(|| panic!("{words} listed"));
        assert_eq!(made["schedule"]["type"], "once");
        let at: jiff::Timestamp = made["schedule"]["at"].as_str().unwrap().parse().unwrap();
        at.to_zoned(jiff::tz::TimeZone::system())
    };

    // On a day's head: a new prompt that day, in the morning.
    right_click(cx, head);
    until(cx, "the day's menu", |cx| {
        cx.debug_bounds("menu-label-New prompt this day at 09:00")
            .is_some()
    });
    click(cx, "menu-label-New prompt this day at 09:00");
    until(cx, "the editor for that day", |cx| {
        cx.debug_bounds("scheduled-prompt").is_some()
    });
    let at = save_as(cx, "echo from the day");
    assert_eq!(
        (at.date(), at.hour(), at.minute()),
        (sunday, 9, 0),
        "that day at nine"
    );

    // On an empty time: a new prompt then, once. The lowest hour the
    // week shows, just under its rule, where no notice stands: a notice
    // (the 'saved' one, bottom right) takes a right press for its own
    // Copy menu (ahjo-psb9).
    let week = cx.debug_bounds("operations-calendar").expect("the week");
    let notices: Vec<_> = ["status", "toast"]
        .into_iter()
        .filter_map(|n| cx.debug_bounds(n))
        .collect();
    let (hour, slot) = (1..24)
        .rev()
        .find_map(|h| {
            let rule = cx.debug_bounds(leak(format!("calendar-rule-{h}")))?;
            let slot = gpui::point(week.right() - gpui::px(20.), rule.top() + gpui::px(4.));
            let free = !notices.iter().any(|n| n.contains(&slot));
            (rule.top() + gpui::px(30.) < week.bottom() && free).then_some((h, slot))
        })
        .expect("an hour in sight, no notice over it");
    cx.simulate_mouse_down(slot, gpui::MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(slot, gpui::MouseButton::Right, Modifiers::none());
    until(cx, "the time's menu", |cx| {
        cx.debug_bounds("menu-label-New prompt here").is_some()
    });
    assert!(
        cx.debug_bounds("scheduled-prompt").is_none(),
        "the press itself made nothing"
    );
    cx.simulate_keystrokes("n");
    until(cx, "the editor at that time", |cx| {
        cx.debug_bounds("scheduled-prompt").is_some()
    });
    let at = save_as(cx, "echo from the menu");
    assert_eq!(
        (at.date(), at.hour(), at.minute()),
        (sunday, hour, 0),
        "the time pressed"
    );
    let _ = std::fs::remove_dir_all(settings_dir("menus"));
}

/// A session's own menu asks for a new prompt to it: the editor opens with
/// the session chosen and the caret in the prompt, and what is saved goes to
/// that session.
#[gpui::test]
fn a_new_prompt_asked_for_a_session_has_it_chosen(cx: &mut TestAppContext) {
    let Some(running) = start() else {
        assert!(
            std::env::var_os("AHJO_REQUIRE_TMUX").is_none(),
            "AHJO_REQUIRE_TMUX is set but tmux did not start"
        );
        return;
    };
    cx.update(|cx| cx.set_global(Asked::default()));
    let (shell, cx) = open_pages(
        cx,
        &running,
        "for-a-session",
        &[ahjo_scheduled_app::build, toy_files],
    );
    publish_sessions(&shell, &running.id, cx);
    let sessions = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("sessions", &[]));
    let ask = ahjo_app_kit::Ask::Reveal {
        what: "new-prompt".into(),
        id: "beta".into(),
        node: Some(ahjo_core::NodeId(running.id.clone())),
        part: None,
        beside: false,
    };
    // From another page: Operations comes forward, then its editor.
    shell.update_in(cx, |s, window, cx| s.show_id("toy-files", window, cx));
    until(cx, "the other page", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("toy-files")
    });
    cx.update(|_, cx| sessions.ask(ask, cx))
        .expect("Operations answers it");
    until(cx, "the editor with beta chosen", |cx| {
        cx.debug_bounds("scheduled-prompt").is_some() && cx.debug_bounds("chosen-:beta").is_some()
    });
    cx.simulate_input("echo for beta");
    click(cx, "form-save");
    until(cx, "the prompt saved for beta alone", |_| {
        listed(&running.url)
            .iter()
            .any(|p| p["name"] == "echo for beta" && p["sessions"] == json!(["beta"]))
    });
    let _ = std::fs::remove_dir_all(settings_dir("for-a-session"));
}

/// Asks for a new prompt to `session` beside the page shown, as its menu does.
fn ask_beside(shell: &Entity<Shell>, node: &str, session: &str, cx: &mut VisualTestContext) {
    let sessions = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("sessions", &[]));
    let ask = ahjo_app_kit::Ask::Reveal {
        what: "new-prompt".into(),
        id: session.into(),
        node: Some(ahjo_core::NodeId(node.into())),
        part: None,
        beside: true,
    };
    cx.update(|_, cx| sessions.ask(ask, cx))
        .expect("Operations answers it");
}

fn has(cx: &mut VisualTestContext, selector: String) -> bool {
    cx.debug_bounds(Box::leak(selector.into_boxed_str()))
        .is_some()
}

/// Beside another page, a session's menu opens the panel: its prompt is
/// written and saved there with the page unchanged, the session's own
/// prompts are listed and acted on, and what changes on the node shows,
/// though Operations was never opened.
#[gpui::test]
fn a_prompt_is_scheduled_beside_the_page_shown(cx: &mut TestAppContext) {
    let Some(running) = start() else {
        assert!(
            std::env::var_os("AHJO_REQUIRE_TMUX").is_none(),
            "AHJO_REQUIRE_TMUX is set but tmux did not start"
        );
        return;
    };
    cx.update(|cx| cx.set_global(Asked::default()));
    let (shell, cx) = open_beside(cx, &running, "beside");
    focus_session(&shell, &running.id, Some("alpha"), cx);
    ask_beside(&shell, &running.id, "beta", cx);
    until(cx, "the panel with beta chosen", |cx| {
        has(cx, "prompts-panel".into()) && has(cx, "chosen-:beta".into())
    });
    assert_eq!(
        shell.read_with(cx, |s, _| s.shown_page()),
        Some("toy-files"),
        "the page shown stays"
    );
    // The keyboard is in the text, and Ctrl+Enter saves for that session.
    cx.simulate_input("echo beside");
    cx.simulate_keystrokes("ctrl-enter");
    until(cx, "the prompt saved for beta alone", |_| {
        listed(&running.url)
            .iter()
            .any(|p| p["name"] == "echo beside" && p["sessions"] == json!(["beta"]))
    });
    let id = listed(&running.url)
        .iter()
        .find(|p| p["name"] == "echo beside")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let coming = format!("prompts-coming-{id}");
    until(cx, "it among beta's coming ones", |cx| {
        has(cx, coming.clone())
    });
    assert!(
        !has(cx, format!("prompts-coming-{}", running.prompt)),
        "alpha's prompt is not beta's"
    );

    // Its row's menu pauses it, and the CLI resumes it: both show.
    let row: &'static str = Box::leak(coming.clone().into_boxed_str());
    right_click(cx, row);
    until(cx, "the prompt's menu", |cx| {
        has(cx, "menu-label-Pause".into())
    });
    cx.simulate_keystrokes("p");
    until(cx, "paused on the node", |_| {
        listed(&running.url)
            .iter()
            .any(|p| p["id"] == id.as_str() && p["paused"] == true)
    });
    cli_call(
        &running.url,
        &[
            "create",
            "--name",
            "from-cli",
            "--prompt",
            "echo cli",
            "--sessions",
            "beta",
            "--every",
            "60",
        ],
    );
    let made = listed(&running.url)
        .iter()
        .find(|p| p["name"] == "from-cli")
        .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    until(cx, "the CLI's prompt in the panel", |cx| {
        has(cx, format!("prompts-coming-{made}"))
    });

    // A click edits it there; the session stays its own.
    click(
        cx,
        Box::leak(format!("prompts-coming-{made}").into_boxed_str()),
    );
    until(cx, "it in the editor", |cx| has(cx, "form-cancel".into()));
    cx.simulate_input("!");
    cx.simulate_keystrokes("ctrl-enter");
    until(cx, "the edit on the node", |_| {
        let shown = cli_call(&running.url, &["show", &made]);
        shown["scheduled_prompt"]["prompt"]
            .as_str()
            .is_some_and(|p| p.contains('!'))
    });

    until(cx, "a new prompt in its place", |cx| {
        !has(cx, "form-cancel".into())
    });

    // The words, Tab, the time, Ctrl+Enter: it goes at the next 01:30.
    cx.simulate_input("at night");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("25:00");
    cx.simulate_keystrokes("ctrl-enter");
    cx.run_until_parked();
    assert!(
        !listed(&running.url).iter().any(|p| p["name"] == "at night"),
        "no such time saves nothing"
    );
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("130");
    cx.simulate_keystrokes("ctrl-enter");
    assert_eq!(goes_at(cx, &running.url, "at night"), (1, 30));

    // The keyboard is back in the text. A quick time fills the same field,
    // and a step moves it a quarter on.
    until(cx, "a new prompt again", |cx| {
        !has(cx, "form-cancel".into())
    });
    cx.simulate_input("in the morning");
    click(cx, "quick-tomorrow");
    // Clicked, the time is all chosen: what is typed replaces it.
    click(cx, "scheduled-time");
    cx.run_until_parked();
    cx.simulate_input("tomorrow");
    cx.simulate_keystrokes("up");
    let time = cx.debug_bounds("scheduled-time").expect("the time");
    cx.simulate_event(gpui::ScrollEvent {
        position: time.center(),
        delta: gpui::ScrollDelta::Lines(gpui::point(0., 3.)),
        ..Default::default()
    });
    cx.simulate_keystrokes("ctrl-enter");
    assert_eq!(goes_at(cx, &running.url, "in the morning"), (9, 30));

    // Sent now, it is among the last sends.
    let made_row: &'static str = Box::leak(format!("prompts-coming-{made}").into_boxed_str());
    right_click(cx, made_row);
    until(cx, "Send now", |cx| has(cx, "menu-label-Send now".into()));
    click(cx, "menu-label-Send now");
    until(cx, "its send", |cx| {
        has(cx, format!("prompts-sent-0-{made}"))
    });
    assert!(
        !has(cx, format!("prompts-sent-0-{made}-why")),
        "it went well"
    );

    // What the CLI does to it shows; Delete asks once more.
    cli_call(&running.url, &["pause", &made]);
    until(cx, "the CLI's pause, by its menu's Resume", |cx| {
        right_click(cx, made_row);
        let is_paused = has(cx, "menu-label-Resume".into());
        if !is_paused {
            cx.simulate_keystrokes("escape");
        }
        is_paused
    });
    click(cx, "menu-label-Delete");
    assert!(has(cx, made_row.into()), "pressed once, it is still there");
    click(cx, "menu-label-Delete");
    until(cx, "it gone", |cx| !has(cx, made_row.into()));
    cli_call(&running.url, &["delete", &id]);
    until(cx, "the one the CLI deleted gone", |cx| {
        !has(cx, coming.clone())
    });

    // Operations has the whole calendar, and the panel is not beside it.
    click(cx, "prompts-open-operations");
    until(cx, "Operations", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("scheduled")
            && !has(cx, "prompts-panel".into())
    });
    let _ = std::fs::remove_dir_all(settings_dir("beside"));
}

/// When the prompt `name` goes once, on this computer's clock, within the
/// coming two days.
fn goes_at(cx: &mut VisualTestContext, url: &str, name: &str) -> (i8, i8) {
    until(cx, "it on the node", |_| {
        listed(url).iter().any(|p| p["name"] == name)
    });
    let made = listed(url).into_iter().find(|p| p["name"] == name).unwrap();
    let at: jiff::Timestamp = made["next_send"].as_str().unwrap().parse().unwrap();
    let ahead = at.duration_since(jiff::Timestamp::now());
    assert!(ahead < jiff::SignedDuration::from_hours(48), "{made}");
    let at = at.to_zoned(jiff::tz::TimeZone::system());
    (at.hour(), at.minute())
}

/// The panel follows the focused session, and a prompt with words in it
/// stays with the session it was written for.
#[gpui::test]
fn a_prompt_being_written_stays_with_its_session(cx: &mut TestAppContext) {
    let Some(running) = start() else {
        assert!(
            std::env::var_os("AHJO_REQUIRE_TMUX").is_none(),
            "AHJO_REQUIRE_TMUX is set but tmux did not start"
        );
        return;
    };
    cx.update(|cx| cx.set_global(Asked::default()));
    let (shell, cx) = open_beside(cx, &running, "follows");
    let nudge = format!("prompts-coming-{}", running.prompt);
    focus_session(&shell, &running.id, Some("beta"), cx);
    cx.simulate_keystrokes("ctrl-shift-l");
    until(cx, "the panel on beta", |cx| has(cx, "chosen-:beta".into()));
    assert!(!has(cx, nudge.clone()), "beta has none");
    // Nothing written: list and prompt follow.
    focus_session(&shell, &running.id, Some("alpha"), cx);
    until(cx, "alpha's prompts and a prompt to alpha", |cx| {
        has(cx, nudge.clone()) && has(cx, "chosen-:alpha".into())
    });
    // Written, the prompt stays alpha's while the list goes on.
    cx.simulate_input("echo for alpha");
    focus_session(&shell, &running.id, Some("beta"), cx);
    until(cx, "beta's list", |cx| !has(cx, nudge.clone()));
    assert!(has(cx, "chosen-:alpha".into()), "still alpha's");
    // Asked for another session, it is kept until asked again.
    ask_beside(&shell, &running.id, "beta", cx);
    cx.run_until_parked();
    assert!(has(cx, "chosen-:alpha".into()), "asked once");
    // Words typed at once are not alpha's, nor do they call off the asking.
    cx.simulate_input("for beta");
    ask_beside(&shell, &running.id, "beta", cx);
    until(cx, "asked twice, a prompt to beta", |cx| {
        has(cx, "chosen-:beta".into())
    });
    // No session in front: every session's coming prompts.
    focus_session(&shell, &running.id, None, cx);
    until(cx, "all that is coming", |cx| has(cx, nudge.clone()));
    let _ = std::fs::remove_dir_all(settings_dir("follows"));
}

/// Left open when the app closed, the panel is there again with its prompts.
#[gpui::test]
fn after_a_restart_the_panel_is_back(cx: &mut TestAppContext) {
    let Some(running) = start() else {
        assert!(
            std::env::var_os("AHJO_REQUIRE_TMUX").is_none(),
            "AHJO_REQUIRE_TMUX is set but tmux did not start"
        );
        return;
    };
    std::fs::create_dir_all(settings_dir("back")).expect("a folder");
    let tab = json!({ "page": "scheduled", "name": "Prompts", "place": "prompts" });
    ahjo_testkit::app::left_open(&settings_dir("back"), vec![tab], 0);
    cx.update(|cx| cx.set_global(Asked::default()));
    let (_, cx) = open_beside(cx, &running, "back");
    until(cx, "every session's coming prompts", |cx| {
        has(cx, format!("prompts-coming-{}", running.prompt))
    });
    let _ = std::fs::remove_dir_all(settings_dir("back"));
}

/// The app with the toy Files page in front and Operations never shown.
fn open_beside<'a>(
    cx: &'a mut TestAppContext,
    running: &Served<Fixture>,
    name: &str,
) -> (Entity<Shell>, &'a mut VisualTestContext) {
    open_on(
        cx,
        running,
        name,
        &[toy_files, ahjo_scheduled_app::build],
        "toy-files",
    )
}

/// The editor beside a slot is a popup like any other: a menu opened in
/// it closes back into the draft, Escape on a changed draft only warns,
/// and in a short, narrow window its verb stays in view and saves.
#[gpui::test]
fn the_editor_keeps_its_draft_and_its_verb_in_any_window(cx: &mut TestAppContext) {
    let Some(running) = start() else {
        assert!(
            std::env::var_os("AHJO_REQUIRE_TMUX").is_none(),
            "AHJO_REQUIRE_TMUX is set but tmux did not start"
        );
        return;
    };
    let (shell, cx) = open_page(cx, &running, "editor");
    publish_sessions(&shell, &running.id, cx);
    // Next week, so the slot pressed is still to come.
    let today = jiff::Zoned::now()
        .with_time_zone(jiff::tz::TimeZone::system())
        .date();
    let back = i64::from(today.weekday().to_monday_zero_offset());
    let next: &'static str = Box::leak(
        format!(
            "operations-range-{}",
            today.checked_add(jiff::Span::new().days(7 - back)).unwrap()
        )
        .into_boxed_str(),
    );
    until(cx, "the week", |cx| {
        cx.debug_bounds("operations-on").is_some()
    });
    click(cx, "operations-on");
    // Its range names it before its calendar is drawn.
    until(cx, "next week drawn", |cx| {
        cx.debug_bounds(next).is_some() && cx.debug_bounds("operations-calendar").is_some()
    });
    let week = cx.debug_bounds("operations-calendar").expect("the week");
    cx.simulate_click(week.center(), Modifiers::none());
    until(cx, "the editor beside the slot", |cx| {
        cx.debug_bounds("scheduled-prompt").is_some()
    });
    click(cx, "scheduled-send-to");
    cx.simulate_input("alpha");
    let alpha: &'static str = Box::leak(format!("send-to-{}|:alpha", running.id).into_boxed_str());
    until(cx, "alpha found", |cx| cx.debug_bounds(alpha).is_some());
    click(cx, alpha);
    until(cx, "alpha chosen", |cx| {
        cx.debug_bounds("chosen-:alpha").is_some()
    });
    click(cx, "scheduled-prompt");
    cx.simulate_input("echo draft");

    // Escape closes the cadences' menu only; typing goes on in the draft.
    click(cx, "form-repeat");
    until(cx, "the Repeat choices", |cx| {
        cx.debug_bounds("scheduled-more").is_some()
    });
    click(cx, "scheduled-more");
    until(cx, "the cadences", |cx| {
        cx.debug_bounds("menu-label-Cron").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "the menu gone", |cx| {
        cx.debug_bounds("menu-label-Cron").is_none()
    });
    // A zone picked from its menu leaves the draft as typed, and typing
    // goes on there.
    click(cx, "scheduled-zone");
    until(cx, "the zones", |cx| {
        cx.debug_bounds("menu-label-UTC").is_some()
    });
    click(cx, "menu-label-UTC");
    until(cx, "the zone menu gone", |cx| {
        cx.debug_bounds("menu-label-UTC").is_none()
    });
    cx.simulate_input(" kept");

    // The × on the changed draft asks first, as Escape does (below): the
    // editor keeps it and says why.
    click(cx, "popup-close");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("scheduled-prompt").is_some(),
        "the ×: it stays open"
    );

    // A window too short and narrow for the editor: its verb is still in
    // view, and its save closes it even though Escape could not.
    cx.simulate_resize(gpui::size(gpui::px(480.), gpui::px(300.)));
    cx.run_until_parked();
    let window = cx.update(|window, _| window.viewport_size());
    // Drawn again as it is, nothing moves: it stands where it will stay.
    let drawn = cx.debug_bounds("scheduled-form");
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds("scheduled-form"), drawn, "no jump");
    let verb = cx.debug_bounds("form-save").expect("the verb drawn");
    let form = cx.debug_bounds("scheduled-form").expect("the form drawn");
    let close = cx.debug_bounds("popup-close").expect("the popup's ×");
    assert!(
        verb.bottom() <= window.height && verb.right() <= window.width,
        "the verb {verb:?} is inside the window {window:?}"
    );
    assert!(
        form.right() <= close.left(),
        "the form {form:?} gives way to the room beside the × {close:?}"
    );
    // Its fields scroll under the verb, which stays where it is.
    let field = cx.debug_bounds("scheduled-prompt").expect("the prompt");
    cx.simulate_event(gpui::ScrollEvent {
        position: field.center(),
        delta: gpui::ScrollDelta::Lines(gpui::point(0., -3.)),
        ..Default::default()
    });
    cx.run_until_parked();
    let scrolled = cx.debug_bounds("scheduled-prompt").expect("the prompt");
    assert!(scrolled.top() < field.top(), "{field:?} to {scrolled:?}");
    assert_eq!(cx.debug_bounds("form-save"), Some(verb), "the verb stays");
    // Ctrl+Enter is the verb, wherever the keyboard is in the form.
    click(cx, "scheduled-prompt");
    cx.simulate_keystrokes("ctrl-enter");
    until(cx, "the editor closed by its save", |cx| {
        cx.debug_bounds("scheduled-prompt").is_none()
    });
    let saved = listed(&running.url);
    let kept = saved
        .iter()
        .find(|p| p["name"] == "echo draft kept")
        .unwrap_or_else(|| {
            panic!("the draft as typed, across the menus (its first line names it): {saved:?}")
        });
    assert_eq!(kept["schedule"]["timezone"], "UTC", "the zone picked");

    // Saved, the keys are the page's again: N opens a new draft with the
    // keyboard in it, and a changed draft goes on the second Escape.
    cx.simulate_resize(gpui::size(gpui::px(1200.), gpui::px(800.)));
    cx.simulate_keystrokes("n");
    until(cx, "a new draft from the keyboard", |cx| {
        cx.debug_bounds("scheduled-prompt").is_some()
    });
    // N opens it against the head's New, not wherever the pointer was.
    let new = cx.debug_bounds("scheduled-new").expect("New");
    let form = cx.debug_bounds("scheduled-form").expect("the form");
    assert!(
        form.top() >= new.bottom() && form.top() - new.bottom() < gpui::px(24.),
        "under New {new:?}: {form:?}"
    );
    cx.simulate_input("echo second");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("scheduled-prompt").is_some(),
        "the first Escape only asks"
    );
    cx.simulate_keystrokes("escape");
    until(cx, "the draft let go", |cx| {
        cx.debug_bounds("scheduled-prompt").is_none()
    });
    let _ = std::fs::remove_dir_all(settings_dir("editor"));
}

#[gpui::test]
fn the_page_shows_prompts_on_the_week_and_makes_them_where_pressed(cx: &mut TestAppContext) {
    let Some(running) = start() else {
        assert!(
            std::env::var_os("AHJO_REQUIRE_TMUX").is_none(),
            "AHJO_REQUIRE_TMUX is set but tmux did not start"
        );
        return;
    };
    let (node, prompt) = (&running.id, &running.prompt);
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    let (shell, cx) = open_page(cx, &running, "journey");
    // Both prompts send more often than every two hours: each is a band a
    // day on the week, not a mark an hour. A node with no timers to give
    // says no error of them.
    let band = leak(format!("band-{prompt}"));
    until(cx, "the CLI's prompt on the week", |cx| {
        cx.debug_bounds(band).is_some() && cx.debug_bounds("band-tsk_existing").is_some()
    });
    assert!(cx.debug_bounds("operations-problem").is_none());

    // A press on it opens its details card, with what can be done.
    click(cx, band);
    until(cx, "the card to open", |cx| {
        cx.debug_bounds("prompt-send").is_some() && cx.debug_bounds("card-title-nudge").is_some()
    });
    click(cx, "prompt-pause-false");
    until(cx, "Resume offered", |cx| {
        cx.debug_bounds("prompt-pause-true").is_some()
    });
    click(cx, "prompt-pause-true");
    until(cx, "resumed from the card", |cx| {
        cx.debug_bounds("prompt-pause-false").is_some()
    });
    assert!(cx.debug_bounds("card-pressed").is_some(), "the day pressed");
    cli_call(&running.url, &["pause", prompt]);
    until(cx, "CLI pause on the open page", |cx| {
        cx.debug_bounds("prompt-pause-true").is_some()
    });
    cli_call(&running.url, &["resume", prompt]);
    until(cx, "CLI resume on the open page", |cx| {
        cx.debug_bounds("prompt-pause-false").is_some()
    });
    cli_call(
        &running.url,
        &["edit", prompt, "--name", "CLI edited prompt"],
    );
    until(cx, "CLI edit on the open page", |cx| {
        cx.debug_bounds("card-title-CLI edited prompt").is_some()
    });
    let copied = cli_call(&running.url, &["copy", prompt]);
    let copy = leak(format!(
        "band-{}",
        copied["scheduled_prompt"]["id"].as_str().unwrap()
    ));
    until(cx, "CLI copy on the open page", |cx| {
        cx.debug_bounds(copy).is_some()
    });
    // A card whose prompt is deleted elsewhere says so and offers no act:
    // its letters reach nothing, least of all the prompt beside it.
    cx.simulate_keystrokes("escape");
    click(cx, copy);
    until(cx, "the copy's card", |cx| {
        cx.debug_bounds("prompt-send").is_some()
    });
    cli_call(
        &running.url,
        &["delete", copied["scheduled_prompt"]["id"].as_str().unwrap()],
    );
    until(cx, "the card says it is gone", |cx| {
        cx.debug_bounds("card-gone").is_some()
    });
    assert!(cx.debug_bounds("prompt-send").is_none());
    cx.simulate_keystrokes("n p");
    cx.run_until_parked();
    let original = listed(&running.url)
        .into_iter()
        .find(|p| p["id"] == prompt.as_str())
        .expect("the prompt");
    assert_eq!(original["paused"], false, "P paused nothing");
    assert!(
        cx.debug_bounds("scheduled-prompt").is_none(),
        "N made nothing"
    );
    cx.simulate_keystrokes("escape");
    click(cx, band);
    until(cx, "the prompt's card again", |cx| {
        cx.debug_bounds("card-title-CLI edited prompt").is_some()
    });

    // Escape puts the card away.
    cx.simulate_keystrokes("escape");
    until(cx, "the card put away", |cx| {
        cx.debug_bounds("card-title-CLI edited prompt").is_none()
    });
    // Publish the two scratch tmux sessions as the Sessions page does.
    publish_sessions(&shell, node, cx);

    // A press on an empty time of next week opens the editor beside it,
    // to send once at that time.
    let monday = |weeks: i64| {
        let today = jiff::Zoned::now()
            .with_time_zone(jiff::tz::TimeZone::system())
            .date();
        let back = i64::from(today.weekday().to_monday_zero_offset());
        today
            .checked_add(jiff::Span::new().days(7 * weeks - back))
            .unwrap()
    };
    let range = |weeks: i64| leak(format!("operations-range-{}", monday(weeks)));
    assert!(cx.debug_bounds(range(0)).is_some(), "this week's dates");
    click(cx, "operations-on");
    until(cx, "next week's dates in the head", |cx| {
        cx.debug_bounds(range(1)).is_some()
    });
    let week = cx.debug_bounds("operations-calendar").expect("the week");
    let sunday_evening = gpui::point(
        week.origin.x + week.size.width - gpui::px(20.),
        week.origin.y + week.size.height - gpui::px(20.),
    );
    cx.simulate_click(sunday_evening, Modifiers::none());
    // A session is found by typing its name where the prompt goes to.
    let choose = |cx: &mut gpui::VisualTestContext, name: &str| {
        let row = leak(format!("send-to-{node}|:{name}"));
        click(cx, "scheduled-send-to");
        cx.simulate_input(name);
        until(cx, "the session found", |cx| cx.debug_bounds(row).is_some());
        click(cx, row);
    };
    until(cx, "the editor beside the slot", |cx| {
        cx.debug_bounds("scheduled-send-to").is_some()
            && cx.debug_bounds("scheduled-prompt").is_some()
    });
    choose(cx, "alpha");
    until(cx, "alpha chosen", |cx| {
        cx.debug_bounds("chosen-:alpha").is_some()
    });
    click(cx, "scheduled-prompt");
    cx.simulate_input("echo once-42");
    click(cx, "form-save");
    until(cx, "the once prompt saved", |cx| {
        cx.debug_bounds("scheduled-prompt").is_none()
    });
    let listed = || listed(&running.url);
    let named = |prompts: &[serde_json::Value], name: &str| {
        prompts
            .iter()
            .find(|t| t["name"] == name)
            .cloned()
            .unwrap_or_else(|| panic!("{name} listed in {prompts:?}"))
    };
    let once = named(&listed(), "echo once-42");
    assert_eq!(once["schedule"]["type"], "once");
    let at: jiff::Timestamp = once["schedule"]["at"].as_str().unwrap().parse().unwrap();
    let local = at.to_zoned(jiff::tz::TimeZone::system());
    assert_eq!(
        local.date().weekday(),
        jiff::civil::Weekday::Sunday,
        "{local}"
    );
    assert!(at > jiff::Timestamp::now(), "next week");
    let mark = leak(format!(
        "occurrence-{}-Coming",
        once["id"].as_str().unwrap()
    ));
    // Saved, it is a mark on the week where it was pressed; no card or
    // panel opens over it.
    until(cx, "the once prompt on the week", |cx| {
        cx.debug_bounds(mark).is_some()
    });
    assert!(cx.debug_bounds("card-title-echo once-42").is_none());

    // New from the head, to both sessions, every so often.
    click(cx, "operations-today");
    click(cx, "scheduled-new");
    until(cx, "the editor", |cx| {
        cx.debug_bounds("scheduled-send-to").is_some()
    });
    choose(cx, "alpha");
    choose(cx, "beta");
    until(cx, "both chosen", |cx| {
        cx.debug_bounds("chosen-:beta").is_some() && cx.debug_bounds("chosen-:alpha").is_some()
    });
    // Its × lets a session go again.
    click(cx, "let-go-:beta");
    until(cx, "beta let go", |cx| {
        cx.debug_bounds("chosen-:beta").is_none()
    });
    choose(cx, "beta");
    until(cx, "beta chosen again", |cx| {
        cx.debug_bounds("chosen-:beta").is_some()
    });
    click(cx, "scheduled-prompt");
    cx.simulate_input("echo journey-42");
    // Every waits behind Repeat and its "⋯".
    click(cx, "form-repeat");
    until(cx, "the Repeat choices", |cx| {
        cx.debug_bounds("scheduled-more").is_some()
    });
    click(cx, "scheduled-more");
    until(cx, "the cadences", |cx| {
        cx.debug_bounds("menu-label-Every…").is_some()
    });
    click(cx, "menu-label-Every…");
    click(cx, "form-save");
    until(cx, "the prompt created", |cx| {
        cx.debug_bounds("scheduled-prompt").is_none()
    });
    let created = named(&listed(), "echo journey-42");
    assert_eq!(created["schedule"]["type"], "interval");
    assert_eq!(created["sessions"].as_array().unwrap().len(), 2);
    // Its band opens its card.
    let made = leak(format!("band-{}", created["id"].as_str().unwrap()));
    let open_card = |cx: &mut gpui::VisualTestContext, name: &str| {
        let title = leak(format!("card-title-{name}"));
        until(cx, "its band", |cx| cx.debug_bounds(made).is_some());
        click(cx, made);
        until(cx, "its card", |cx| cx.debug_bounds(title).is_some());
    };
    open_card(cx, "echo journey-42");
    click(cx, "prompt-send");
    until(cx, "the send in its history", |cx| {
        cx.debug_bounds("prompt-history-0-success").is_some()
    });
    // E is the card's Edit.
    cx.simulate_keystrokes("e");
    until(cx, "the editor on the prompt", |cx| {
        cx.debug_bounds("scheduled-prompt").is_some()
    });
    click(cx, "scheduled-prompt");
    cx.simulate_keystrokes("ctrl-a");
    // A name that was the first line follows the edited one.
    cx.simulate_input("echo journey-42 edited");
    click(cx, "form-save");
    until(cx, "updated prompt", |cx| {
        cx.debug_bounds("scheduled-prompt").is_none()
    });
    // Duplicate and Delete wait in the card's "…" menu.
    open_card(cx, "echo journey-42 edited");
    click(cx, "prompt-more");
    until(cx, "the prompt's menu", |cx| {
        cx.debug_bounds("menu-label-Duplicate").is_some()
    });
    click(cx, "menu-label-Duplicate");
    until(cx, "the copy's editor", |cx| {
        cx.debug_bounds("scheduled-more").is_some()
    });
    assert!(
        !listed()
            .iter()
            .any(|t| t["name"] == "echo journey-42 edited (copy)"),
        "nothing is saved until the copy's editor is"
    );
    click(cx, "scheduled-more");
    until(cx, "the cadences", |cx| {
        cx.debug_bounds("menu-label-Cron").is_some()
    });
    click(cx, "menu-label-Cron");
    until(cx, "cron field", |cx| {
        cx.debug_bounds("scheduled-cron").is_some()
    });
    click(cx, "scheduled-cron");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("0 9 * * 1");
    click(cx, "form-save");
    until(cx, "the copy saved", |cx| {
        cx.debug_bounds("scheduled-prompt").is_none()
    });
    let prompts = listed();
    let cron = named(&prompts, "echo journey-42 edited (copy)");
    assert_eq!(cron["schedule"]["expression"], "0 9 * * 1");
    assert_eq!(cron["paused"], true, "a copy starts paused");
    let copy_send = leak(format!(
        "occurrence-{}-Paused",
        cron["id"].as_str().unwrap()
    ));
    // Search narrows the week, and the agenda with it, which lists the
    // week's times by day: the prompt made above, every half hour, a line
    // a day.
    // Its letters are the search's, not the page's keys (N, A, T).
    click(cx, "operations-search");
    cx.simulate_input("journey");
    until(cx, "the week narrowed to what was found", |cx| {
        cx.debug_bounds(band).is_none()
    });
    assert!(
        cx.debug_bounds("scheduled-prompt").is_none(),
        "the n of journey opened no editor"
    );
    click(cx, "operations-agenda");
    until(cx, "the agenda, narrowed too", |cx| {
        cx.debug_bounds("agenda-echo journey-42 edited").is_some()
            && cx.debug_bounds("agenda-CLI edited prompt").is_none()
            && cx.debug_bounds("operations-calendar").is_none()
    });
    click(cx, "operations-week");
    click(cx, "operations-search");
    cx.simulate_keystrokes("ctrl-a backspace");
    until(cx, "the week again, all of it", |cx| {
        cx.debug_bounds("operations-calendar").is_some() && cx.debug_bounds(band).is_some()
    });

    // Next Monday's paused send opens the copy's card.
    click(cx, "operations-on");
    until(cx, "the copy's paused send", |cx| {
        cx.debug_bounds(copy_send).is_some()
    });
    click(cx, copy_send);
    until(cx, "the copy's card", |cx| {
        cx.debug_bounds("card-title-echo journey-42 edited (copy)")
            .is_some()
    });
    click(cx, "prompt-more");
    until(cx, "the prompt's menu", |cx| {
        cx.debug_bounds("menu-label-Delete").is_some()
    });
    // The first click on Delete only asks; the prompt stays.
    click(cx, "menu-label-Delete");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("menu-label-Delete").is_some(),
        "the menu asks again"
    );
    click(cx, "menu-label-Delete");
    until(cx, "prompt deleted, its card gone", |cx| {
        cx.debug_bounds("card-title-echo journey-42 edited (copy)")
            .is_none()
    });
    click(cx, "operations-today");
    assert!(
        !listed()
            .iter()
            .any(|t| t["name"] == "echo journey-42 edited (copy)")
    );

    // A daily send dragged from 09:00 to 10:30 on the zoomed week moves
    // the schedule.
    let zone = jiff::tz::TimeZone::system();
    let zone = zone.iana_name().unwrap_or("UTC").to_string();
    let daily = cli_call(
        &running.url,
        &[
            "create",
            "drag-daily",
            "echo drag",
            "alpha",
            "--cron",
            "0 9 * * *",
            "--timezone",
            &zone,
        ],
    );
    let daily_id = daily["scheduled_prompt"]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let send = leak(format!("occurrence-{daily_id}-Coming"));
    click(cx, "operations-on");
    until(cx, "next week's sends of the daily prompt", |cx| {
        cx.debug_bounds(send).is_some() && cx.debug_bounds("calendar-rule-10").is_some()
    });
    // Ctrl+wheel over the send zooms the week's hours, not the app: every
    // hour as tall as the others and taller than before, and the
    // schedule as it was.
    // An hour's height, each rule where an even scale puts it within the
    // half pixel layout rounds to.
    let hour = |cx: &mut gpui::VisualTestContext| -> f32 {
        let at: Vec<f32> = (1..24)
            .map(|h| {
                let rule = leak(format!("calendar-rule-{h}"));
                f32::from(cx.debug_bounds(rule).unwrap().origin.y)
            })
            .collect();
        let hour = (at[22] - at[0]) / 22.;
        for (i, y) in at.iter().enumerate() {
            assert!(
                (y - (at[0] + i as f32 * hour)).abs() <= 0.5,
                "every hour the same height: {at:?}"
            );
        }
        hour
    };
    // Read from a settled frame: the week's first draws its hours at their
    // least height, before it knows its room.
    let [over, _, _] = still(cx, [send, &rule(1), &rule(23)]);
    let over = over.center();
    let before = hour(cx);
    cx.simulate_event(gpui::ScrollEvent {
        position: over,
        delta: gpui::ScrollDelta::Lines(gpui::point(0., 3.)),
        modifiers: Modifiers {
            control: true,
            ..Default::default()
        },
        ..Default::default()
    });
    cx.run_until_parked();
    let zoomed = hour(cx);
    assert!(zoomed > before, "{before} to {zoomed}");
    assert_eq!(
        shell.read_with(cx, |s, cx| s.hub().read(cx).settings.size),
        100,
        "the app keeps its zoom"
    );
    assert_eq!(
        named(&listed(), "drag-daily")["schedule"]["expression"],
        "0 9 * * *"
    );
    // Dragged at the new scale, it lands at the time shown under it. On
    // a node that does not move one send alone, the question says so and
    // offers Every send, which moves the schedule.
    let (from, to) = send_to(cx, send, 10, 30);
    drag(cx, from, to);
    until(cx, "the question at the drop", |cx| {
        cx.debug_bounds("move-card").is_some()
    });
    assert!(cx.debug_bounds("move-only").is_none());
    assert!(cx.debug_bounds("move-why").is_some(), "says why not alone");
    cx.simulate_keystrokes("e");
    until(cx, "the move written", |_| {
        named(&listed(), "drag-daily")["schedule"]["expression"] == "30 10 * * *"
    });
    click(cx, "operations-today");

    // The keyboard alone. N opens a new prompt with the caret already in
    // its prompt: what is typed lands there, so leaving asks first.
    cx.simulate_keystrokes("n");
    until(cx, "the new prompt's editor", |cx| {
        cx.debug_bounds("scheduled-prompt").is_some()
    });
    cx.simulate_input("typed without a click");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("scheduled-prompt").is_some(),
        "Esc asks before discarding what was typed"
    );
    cx.simulate_keystrokes("escape");
    until(cx, "Esc again leaves the editor", |cx| {
        cx.debug_bounds("scheduled-prompt").is_none()
    });

    // Off the week, over the page's head, Ctrl+wheel is the app's zoom.
    let head = cx.debug_bounds("operations-today").unwrap().center();
    cx.simulate_event(gpui::ScrollEvent {
        position: head,
        delta: gpui::ScrollDelta::Lines(gpui::point(0., 3.)),
        modifiers: Modifiers {
            control: true,
            ..Default::default()
        },
        ..Default::default()
    });
    cx.run_until_parked();
    assert_eq!(
        shell.read_with(cx, |s, cx| s.hub().read(cx).settings.size),
        105
    );
    let _ = std::fs::remove_dir_all(settings_dir("journey"));
}

/// A node whose sessions are the testkit's stand-ins, so a test can hold
/// their listings as on a slow node; one prompt to alpha, made through
/// the CLI.
fn start_slow() -> Served<Fixture> {
    midday();
    serve(move || async move {
        let prompts = ahjo_testkit::fresh_dir("scheduled-slow").join("prompts");
        std::fs::create_dir_all(&prompts).unwrap();
        let config = format!("[scheduled]\ndir = {prompts:?}\n");
        let areas: &[Listing] = &[ahjo_testkit::sessions::LISTING, ahjo_scheduled::LISTING];
        let node = Node::start(areas, &config).await.expect("a node");
        let fakes = node.fake_sessions();
        fakes.add("alpha");
        let args: Vec<String> = [
            "create",
            "--name",
            "slow",
            "--prompt",
            "echo hi",
            "--sessions",
            "alpha",
            "--every",
            OFTEN,
            "--node",
            &node.url(),
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            cli::run("scheduled", &args, &mut Vec::new()).await.unwrap(),
            0
        );
        let listed = node.call("scheduled_list", json!({})).await.expect("list");
        let id = listed["scheduled_prompts"][0]["id"]
            .as_str()
            .expect("its id")
            .to_owned();
        Started::new(
            node,
            Fixture {
                prompt: id,
                fakes: Some(fakes),
            },
        )
    })
}

/// The node goes before it has answered a send: the status line says that the
/// send may have been made (ahjo-y9tqk).
#[gpui::test]
fn a_send_without_an_answer_may_have_been_made(cx: &mut TestAppContext) {
    let running = start_slow();
    let fakes = running.fakes.clone().expect("the stand-in sessions");
    let door = Door::to(&running.url);
    let (shell, cx) = open_at(
        cx,
        &door.url,
        "no-answer",
        &[ahjo_scheduled_app::build],
        "scheduled",
    );
    let band: &'static str = format!("band-{}", running.prompt).leak();
    until(cx, "the prompt's band", |cx| {
        cx.debug_bounds(band).is_some()
    });
    click(cx, band);
    until(cx, "its card", |cx| {
        cx.debug_bounds("prompt-send").is_some()
    });
    fakes.hold();
    cx.simulate_keystrokes("n");
    until(cx, "the send on its way", |_| fakes.waiting() > 0);
    cx.simulate_keystrokes("escape");
    door.set(Way::Shut);
    until(cx, "what may have been done", |cx| {
        let said = shell.read_with(cx, |s, cx| {
            let frame = s.hub().read(cx).frame.read(cx);
            frame.status.as_ref().map(|s| s.text.to_string())
        });
        said.is_some_and(|said| {
            said.ends_with("It may have been done all the same: look before you do it again.")
        })
    });
    fakes.release();
    let _ = std::fs::remove_dir_all(settings_dir("no-answer"));
}

/// While the node has not answered an act, every other act on the prompt
/// is refused with the reason and runs nothing: on the card, in its "⋯"
/// and in the prompt's right-click menu. Once it answers, they work again.
#[gpui::test]
fn acts_wait_for_the_nodes_answer_to_the_last(cx: &mut TestAppContext) {
    let running = start_slow();
    let fakes = running.fakes.clone().expect("the stand-in sessions");
    let (_shell, cx) = open_page(cx, &running, "waits");
    let band: &'static str = format!("band-{}", running.prompt).leak();
    until(cx, "the prompt's band", |cx| {
        cx.debug_bounds(band).is_some()
    });
    click(cx, band);
    until(cx, "its card", |cx| {
        cx.debug_bounds("prompt-send").is_some()
    });

    // Send now, on a node slow to list the sessions it checks.
    fakes.hold();
    cx.simulate_keystrokes("n");
    until(cx, "the send on its way", |_| fakes.waiting() > 0);
    let no_editor = |cx: &mut VisualTestContext, what: &str| {
        cx.run_until_parked();
        assert!(
            cx.debug_bounds("scheduled-prompt").is_none(),
            "{what} opened nothing"
        );
    };
    cx.simulate_keystrokes("e");
    no_editor(cx, "the card's E");
    click(cx, "prompt-edit");
    no_editor(cx, "the card's Edit");
    click(cx, "prompt-more");
    until(cx, "the card's menu", |cx| {
        cx.debug_bounds("menu-label-Duplicate").is_some()
    });
    assert!(
        cx.debug_bounds("menu-key-Duplicate").is_none(),
        "refused, no letter"
    );
    assert!(
        cx.debug_bounds("menu-key-Delete").is_none(),
        "refused, no letter"
    );
    click(cx, "menu-label-Duplicate");
    no_editor(cx, "Duplicate");
    click(cx, "menu-label-Delete");
    click(cx, "menu-label-Delete");
    cx.simulate_keystrokes("escape");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    right_click(cx, band);
    until(cx, "the band's menu", |cx| {
        cx.debug_bounds("menu-label-Edit").is_some()
    });
    for act in ["Edit", "Duplicate", "Delete", "Send now"] {
        let key: &'static str = format!("menu-key-{act}").leak();
        assert!(cx.debug_bounds(key).is_none(), "{act} refused");
    }
    click(cx, "menu-label-Edit");
    no_editor(cx, "the menu's Edit");
    cx.simulate_keystrokes("escape");

    // Answered: Edit opens the editor again.
    fakes.release();
    until(cx, "the send answered", |cx| {
        cx.simulate_keystrokes("escape");
        right_click(cx, band);
        cx.run_until_parked();
        cx.debug_bounds("menu-key-Edit").is_some()
    });
    click(cx, "menu-label-Edit");
    until(cx, "the editor", |cx| {
        cx.debug_bounds("scheduled-prompt").is_some()
    });
    let listed = listed(&running.url);
    assert!(
        listed.iter().any(|p| p["id"] == running.prompt.as_str()),
        "the refused Delete deleted nothing: {listed:?}"
    );
    let _ = std::fs::remove_dir_all(settings_dir("waits"));
}

/// On a node that moves sends, the page says it reads changed sends, so a
/// prompt with a moved send is shown as it is, not held with words to
/// update Ahjo, and its next send is where it was moved to.
#[gpui::test]
fn a_prompt_with_a_moved_send_reads_as_it_is(cx: &mut TestAppContext) {
    let running = serve(move || async move {
        let prompts = ahjo_testkit::fresh_dir("scheduled-moved").join("prompts");
        std::fs::create_dir_all(&prompts).unwrap();
        let config = format!("[scheduled]\ndir = {prompts:?}\nmoves = true\n");
        let areas: &[Listing] = &[ahjo_testkit::sessions::LISTING, ahjo_scheduled::LISTING];
        let node = Node::start(areas, &config).await.expect("a node");
        let fakes = node.fake_sessions();
        fakes.add("alpha");
        let made = node
            .call(
                "scheduled_create",
                json!({ "name": "daily", "prompt": "morning", "sessions": ["alpha"],
                    "cron": "0 10 * * *", "timezone": "UTC" }),
            )
            .await
            .expect("made");
        let p = &made["scheduled_prompt"];
        let id = p["id"].as_str().expect("its id").to_owned();
        // Its next send, an hour later.
        let next: jiff::Timestamp = p["next_send"].as_str().unwrap().parse().unwrap();
        node.call(
            "scheduled_move_send",
            json!({ "id": id, "nominal": next, "effective": next,
                "updated_at": p["updated_at"],
                "to": next + jiff::SignedDuration::from_hours(1) }),
        )
        .await
        .expect("moved");
        Started::new(
            node,
            Fixture {
                prompt: id,
                fakes: Some(fakes),
            },
        )
    });
    let (_shell, cx) = open_page(cx, &running, "moved");
    // Next week, where its sends are all still to come.
    click(cx, "operations-on");
    let send: &'static str = format!("occurrence-{}-Coming", running.prompt).leak();
    until(cx, "one of its sends", |cx| cx.debug_bounds(send).is_some());
    click(cx, send);
    until(cx, "its card", |cx| {
        cx.debug_bounds("prompt-send").is_some()
    });
    assert!(
        cx.debug_bounds("card-held").is_none(),
        "read as it is, not held"
    );
}

/// A send of a daily prompt dropped at another time asks Only this send
/// or Every send at the drop. Pointing at Every send shows the week with
/// every send moved and writes nothing; Escape puts it back with no
/// command; Only this send moves that send alone, and the week read again
/// shows it where it went and the others where they were.
#[gpui::test]
fn a_dropped_send_asks_only_this_send_or_every_send(cx: &mut TestAppContext) {
    let zone = jiff::tz::TimeZone::system();
    let zone = zone.iana_name().unwrap_or("UTC").to_string();
    let running = serve(move || async move {
        let prompts = ahjo_testkit::fresh_dir("scheduled-drop").join("prompts");
        std::fs::create_dir_all(&prompts).unwrap();
        let config = format!("[scheduled]\ndir = {prompts:?}\nmoves = true\n");
        let areas: &[Listing] = &[ahjo_testkit::sessions::LISTING, ahjo_scheduled::LISTING];
        let node = Node::start(areas, &config).await.expect("a node");
        let fakes = node.fake_sessions();
        fakes.add("alpha");
        let made = node
            .call(
                "scheduled_create",
                json!({ "name": "daily", "prompt": "morning", "sessions": ["alpha"],
                    "cron": "0 9 * * *", "timezone": zone }),
            )
            .await
            .expect("made");
        let id = made["scheduled_prompt"]["id"].as_str().unwrap().to_owned();
        Started::new(
            node,
            Fixture {
                prompt: id,
                fakes: Some(fakes),
            },
        )
    });
    let id = running.prompt.clone();
    let shown = |date: jiff::civil::Date, time: &str| -> &'static str {
        format!("at-{id}-{date}T{time}").leak()
    };
    let prompt = || cli_call(&running.url, &["show", &running.prompt])["scheduled_prompt"].clone();
    let (shell, cx) = open_page(cx, &running, "drop");
    let said = |cx: &mut VisualTestContext| -> String {
        shell.read_with(cx, |s, cx| {
            let frame = s.hub().read(cx).frame.read(cx);
            frame
                .status
                .as_ref()
                .map(|s| s.text.to_string())
                .unwrap_or_default()
        })
    };
    let ghost = |date: jiff::civil::Date, time: &str| -> &'static str {
        format!("ghost-{}-{date}T{time}", running.prompt).leak()
    };
    // Next week, where every send is still to come: Tuesday's, dropped
    // at 10:30 on Tuesday.
    click(cx, "operations-on");
    let today = jiff::Zoned::now().date();
    let monday = today
        .checked_sub(jiff::Span::new().days(today.weekday().to_monday_zero_offset() as i64))
        .unwrap()
        .checked_add(jiff::Span::new().days(7))
        .unwrap();
    let (tue, wed) = (
        monday.tomorrow().unwrap(),
        monday.tomorrow().unwrap().tomorrow().unwrap(),
    );
    until(cx, "Tuesday's send", |cx| {
        cx.debug_bounds(shown(tue, "09:00")).is_some()
            && cx.debug_bounds("calendar-rule-10").is_some()
    });
    let before = prompt();
    let (from, to) = send_to(cx, shown(tue, "09:00"), 10, 30);
    drag(cx, from, to);
    until(cx, "the question at the drop", |cx| {
        cx.debug_bounds("move-only").is_some() && cx.debug_bounds("move-every").is_some()
    });
    // The dropped send is shown where it was dropped, a dashed ghost
    // where it came from; the others stay.
    assert!(cx.debug_bounds(shown(tue, "10:30")).is_some());
    assert!(cx.debug_bounds(ghost(tue, "09:00")).is_some());
    assert!(cx.debug_bounds(shown(wed, "09:00")).is_some());
    // Pointing at Every send shows every send moved, and writes nothing.
    let every = cx.debug_bounds("move-every").unwrap().center();
    cx.simulate_mouse_move(every, None, Modifiers::none());
    until(cx, "every send previewed", |cx| {
        cx.debug_bounds(shown(wed, "10:30")).is_some()
            && cx.debug_bounds(shown(wed, "09:00")).is_none()
    });
    assert_eq!(prompt(), before, "a preview writes nothing");
    // Off it, the preview goes.
    let words = cx.debug_bounds("move-words").unwrap().center();
    cx.simulate_mouse_move(words, None, Modifiers::none());
    until(cx, "the preview gone", |cx| {
        cx.debug_bounds(shown(wed, "09:00")).is_some()
            && cx.debug_bounds(shown(wed, "10:30")).is_none()
    });
    // Escape puts it back, and makes no command.
    cx.simulate_keystrokes("escape");
    until(cx, "the question gone, the send back", |cx| {
        cx.debug_bounds("move-card").is_none() && cx.debug_bounds(shown(tue, "09:00")).is_some()
    });
    assert!(cx.debug_bounds(shown(tue, "10:30")).is_none());
    assert!(cx.debug_bounds(ghost(tue, "09:00")).is_none());
    assert_eq!(prompt(), before, "Escape writes nothing");
    // So does a press outside the question.
    let (from, to) = send_to(cx, shown(tue, "09:00"), 10, 30);
    drag(cx, from, to);
    until(cx, "the question", |cx| {
        cx.debug_bounds("move-card").is_some()
    });
    let head: &'static str = format!("calendar-day-{wed}").leak();
    click(cx, head);
    until(cx, "the question gone, the send back", |cx| {
        cx.debug_bounds("move-card").is_none() && cx.debug_bounds(shown(tue, "09:00")).is_some()
    });
    assert_eq!(prompt(), before, "a press outside writes nothing");
    // Changed elsewhere while the question was open, either answer is
    // refused by the node: the status line says why, and the week is as
    // the node has it.
    for answer in ["o", "e"] {
        let (from, to) = send_to(cx, shown(tue, "09:00"), 10, 30);
        drag(cx, from, to);
        until(cx, "the question", |cx| {
            cx.debug_bounds("move-card").is_some()
        });
        let text = format!("changed elsewhere before {answer}");
        cli_call(&running.url, &["edit", &running.prompt, "--prompt", &text]);
        cx.simulate_keystrokes(answer);
        until(cx, "the refusal said", |cx| {
            said(cx).starts_with("Not moved:")
        });
        assert!(said(cx).contains("read it again"), "{}", said(cx));
        until(cx, "the week as the node has it", |cx| {
            cx.debug_bounds("move-card").is_none()
                && cx.debug_bounds(shown(tue, "09:00")).is_some()
                && cx.debug_bounds(shown(tue, "10:30")).is_none()
        });
        let now = prompt();
        assert_eq!(now["prompt"], json!(text), "the other change kept");
        assert_eq!(now["schedule"]["expression"], "0 9 * * *");
        assert!(now.get("changed_sends").is_none(), "{now}");
        shell.update(cx, |s, cx| {
            s.hub().update(cx, |h, cx| {
                h.frame.update(cx, |f, cx| {
                    f.status = None;
                    cx.notify();
                })
            })
        });
    }
    // Dropped again, the keyboard points at Every send and back; O moves
    // only this send.
    let (from, to) = send_to(cx, shown(tue, "09:00"), 10, 30);
    drag(cx, from, to);
    until(cx, "the question again", |cx| {
        cx.debug_bounds("move-card").is_some()
    });
    cx.simulate_keystrokes("tab tab");
    until(cx, "Tab to Every send previews it", |cx| {
        cx.debug_bounds(shown(wed, "10:30")).is_some()
    });
    // The pointer crossing Only this send shows it while there; leaving,
    // the keyboard's Every send is pointed at again.
    let only = cx.debug_bounds("move-only").unwrap().center();
    cx.simulate_mouse_move(only, None, Modifiers::none());
    until(cx, "Only this send under the pointer", |cx| {
        cx.debug_bounds(shown(wed, "09:00")).is_some()
    });
    let words = cx.debug_bounds("move-words").unwrap().center();
    cx.simulate_mouse_move(words, None, Modifiers::none());
    until(cx, "the keyboard's Every send again", |cx| {
        cx.debug_bounds(shown(wed, "10:30")).is_some()
    });
    cx.simulate_keystrokes("shift-tab");
    until(cx, "Shift-Tab back to Only this send", |cx| {
        cx.debug_bounds(shown(wed, "09:00")).is_some()
    });
    cx.simulate_keystrokes("o");
    until(cx, "the send moved alone", |_| {
        prompt()["changed_sends"]
            .as_array()
            .is_some_and(|c| c.len() == 1)
    });
    assert_eq!(prompt()["schedule"]["expression"], "0 9 * * *");
    // The week read again, from the node: Tuesday's at 10:30, the rest at
    // 09:00.
    click(cx, "operations-today");
    click(cx, "operations-on");
    until(cx, "the week read again", |cx| {
        cx.debug_bounds(shown(tue, "10:30")).is_some()
            && cx.debug_bounds(shown(tue, "09:00")).is_none()
            && cx.debug_bounds(shown(wed, "09:00")).is_some()
    });
    assert!(cx.debug_bounds("move-card").is_none());
    let _ = std::fs::remove_dir_all(settings_dir("drop"));
}

/// AH83 journey 5: one Repeat choice in words, read from the day pressed,
/// read back as it is chosen and saved as read; an advanced cron tried
/// against a preset and taken back is saved as it was.
#[gpui::test]
fn a_repeat_is_chosen_in_words_from_the_day_pressed(cx: &mut TestAppContext) {
    let zone = jiff::tz::TimeZone::system();
    let zone = zone.iana_name().unwrap_or("UTC").to_string();
    let theirs = zone.clone();
    let running = serve(move || async move {
        let zone = theirs;
        let prompts = ahjo_testkit::fresh_dir("scheduled-repeat").join("prompts");
        std::fs::create_dir_all(&prompts).unwrap();
        let config = format!("[scheduled]\ndir = {prompts:?}\n");
        let areas: &[Listing] = &[ahjo_testkit::sessions::LISTING, ahjo_scheduled::LISTING];
        let node = Node::start(areas, &config).await.expect("a node");
        let fakes = node.fake_sessions();
        fakes.add("alpha");
        let made = node
            .call(
                "scheduled_create",
                json!({ "name": "work hours", "prompt": "look", "sessions": ["alpha"],
                    "cron": "*/15 9-17 * * 1-5", "timezone": zone }),
            )
            .await
            .expect("made");
        let id = made["scheduled_prompt"]["id"].as_str().unwrap().to_owned();
        Started::new(
            node,
            Fixture {
                prompt: id,
                fakes: Some(fakes),
            },
        )
    });
    let leak = |s: String| -> &'static str { s.leak() };
    let (shell, cx) = open_page(cx, &running, "repeat");
    publish_sessions(&shell, &running.id, cx);
    let banner = |text: String| -> &'static str { format!("scheduled-banner-{text}").leak() };

    // Thursday next week, 08:00, pressed.
    click(cx, "operations-on");
    let today = jiff::Zoned::now().date();
    let monday = today
        .checked_sub(jiff::Span::new().days(today.weekday().to_monday_zero_offset() as i64))
        .unwrap()
        .checked_add(jiff::Span::new().days(7))
        .unwrap();
    let thu = monday.checked_add(jiff::Span::new().days(3)).unwrap();
    let head = leak(format!("calendar-day-{thu}"));
    until(cx, "next week", |cx| cx.debug_bounds(head).is_some());
    let x = cx.debug_bounds(head).unwrap().center().x;
    let slot = at_time(cx, x, 8, 0);
    cx.simulate_click(slot, Modifiers::none());
    until(cx, "the editor", |cx| {
        cx.debug_bounds("scheduled-prompt").is_some()
    });
    let day = thu.strftime("%a %-d %b").to_string();
    let n = thu.day();
    let th = match n {
        1 | 21 | 31 => "st",
        2 | 22 => "nd",
        3 | 23 => "rd",
        _ => "th",
    };
    let once = banner(format!("{day} at 08:00"));
    until(cx, "the slot in the time", |cx| {
        cx.debug_bounds(once).is_some()
    });
    click(cx, "form-repeat");
    until(cx, "the Repeat choices", |cx| {
        cx.debug_bounds("mode-Daily").is_some()
    });
    // Each next send counted from now, as the read-back counts it: for
    // Weekly, this week's Thursday until it has gone.
    let next = |cron: &str| {
        let s = ahjo_scheduled_contract::Schedule {
            kind: "cron".into(),
            expression: cron.into(),
            timezone: zone.clone(),
            ..Default::default()
        };
        let at = ahjo_scheduled_contract::schedule::next_send(&s, jiff::Timestamp::now()).unwrap();
        at.to_zoned(jiff::tz::TimeZone::system())
            .strftime("%a %-d %b")
            .to_string()
    };
    for (choice, words, goes) in [
        ("mode-Daily", "Daily at 08:00".into(), next("0 8 * * *")),
        (
            "mode-Weekdays",
            "Weekdays at 08:00".into(),
            next("0 8 * * 1-5"),
        ),
        (
            "mode-Weekly",
            "Weekly on Thursday at 08:00".into(),
            next("0 8 * * 4"),
        ),
        (
            "mode-Monthly",
            format!("Monthly on the {n}{th} at 08:00"),
            next(&format!("0 8 {n} * *")),
        ),
    ] {
        click(cx, choice);
        let (said, goes) = (banner(words), banner(format!("next {goes}")));
        until(cx, said, |cx| {
            cx.debug_bounds(said).is_some() && cx.debug_bounds(goes).is_some()
        });
    }
    // What a repeat cannot read, Once can; back on Monthly its day is kept.
    click(cx, "scheduled-time");
    cx.run_until_parked();
    cx.simulate_input("fri 8");
    let alone = banner("A repeat takes a time alone, like 9:00.".into());
    until(cx, "a day refused", |cx| cx.debug_bounds(alone).is_some());
    click(cx, "mode-Once");
    until(cx, "the day read", |cx| cx.debug_bounds(alone).is_none());
    click(cx, "mode-Monthly");
    let monthly = banner(format!("Monthly on the {n}{th} at 08:00"));
    until(cx, "its day kept", |cx| cx.debug_bounds(monthly).is_some());
    let alpha = leak(format!("send-to-{}|:alpha", running.id));
    click(cx, "scheduled-send-to");
    cx.simulate_input("alpha");
    until(cx, "alpha found", |cx| cx.debug_bounds(alpha).is_some());
    click(cx, alpha);
    until(cx, "alpha chosen", |cx| {
        cx.debug_bounds("chosen-:alpha").is_some()
    });
    click(cx, "scheduled-prompt");
    cx.simulate_input("monthly look");
    click(cx, "form-save");
    until(cx, "saved", |cx| {
        cx.debug_bounds("scheduled-prompt").is_none()
    });
    let made = listed(&running.url)
        .into_iter()
        .find(|p| p["name"] == "monthly look")
        .expect("the new prompt");
    assert_eq!(made["schedule"]["expression"], format!("0 8 {n} * *"));

    // The advanced cron, edited: Weekly tried and Cron taken back saves
    // its text as it was, with the prompt's new words.
    let band = leak(format!("band-{}", running.prompt));
    until(cx, "its band", |cx| cx.debug_bounds(band).is_some());
    click(cx, band);
    until(cx, "its card", |cx| {
        cx.debug_bounds("card-title-work hours").is_some()
    });
    cx.simulate_keystrokes("e");
    until(cx, "the editor on it", |cx| {
        cx.debug_bounds("scheduled-cron").is_some()
    });
    // Weekly reads its day from the prompt's next send.
    let shown = cli_call(&running.url, &["show", &running.prompt])["scheduled_prompt"].clone();
    let goes: jiff::Timestamp = shown["next_send"].as_str().unwrap().parse().unwrap();
    let goes = goes.to_zoned(jiff::tz::TimeZone::system());
    let (name, cron) = (
        goes.strftime("%A").to_string(),
        format!("0 9 * * {}", goes.weekday().to_sunday_zero_offset()),
    );
    click(cx, "mode-Weekly");
    let weekly = banner(format!("Weekly on {name} at 09:00"));
    let goes = banner(format!("next {}", next(&cron)));
    until(cx, "Weekly on the next send's day", |cx| {
        cx.debug_bounds(weekly).is_some() && cx.debug_bounds(goes).is_some()
    });
    click(cx, "scheduled-more");
    until(cx, "the advanced choices", |cx| {
        cx.debug_bounds("menu-label-Cron").is_some()
    });
    click(cx, "menu-label-Cron");
    until(cx, "the cron field", |cx| {
        cx.debug_bounds("scheduled-cron").is_some()
    });
    click(cx, "scheduled-prompt");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("look again");
    click(cx, "form-save");
    until(cx, "saved", |cx| {
        cx.debug_bounds("scheduled-prompt").is_none()
    });
    let kept = cli_call(&running.url, &["show", &running.prompt])["scheduled_prompt"].clone();
    assert_eq!(kept["prompt"], "look again");
    assert_eq!(kept["schedule"]["expression"], "*/15 9-17 * * 1-5");

    // By the keyboard alone: Tab goes from the prompt past the sessions to
    // the cron shown, and Shift+Tab back the way it came.
    until(cx, "its band again", |cx| cx.debug_bounds(band).is_some());
    click(cx, band);
    until(cx, "its card again", |cx| {
        cx.debug_bounds("card-title-work hours").is_some()
    });
    cx.simulate_keystrokes("e");
    until(cx, "the editor again", |cx| {
        cx.debug_bounds("scheduled-cron").is_some()
    });
    click(cx, "scheduled-prompt");
    cx.simulate_keystrokes("tab tab ctrl-a");
    cx.simulate_input("*/20 9-17 * * 1-5");
    cx.simulate_keystrokes("shift-tab shift-tab ctrl-a");
    cx.simulate_input("look back");
    cx.simulate_keystrokes("ctrl-enter");
    until(cx, "saved by the keyboard", |cx| {
        cx.debug_bounds("scheduled-prompt").is_none()
    });
    let kept = cli_call(&running.url, &["show", &running.prompt])["scheduled_prompt"].clone();
    assert_eq!(kept["prompt"], "look back");
    assert_eq!(kept["schedule"]["expression"], "*/20 9-17 * * 1-5");
}

/// A path in a prompt's words is a link in its card: pressed, Files is
/// asked to open it beside the week, on the prompt's node. The panel
/// opening narrows the week, and the card moves with the send it came
/// from (ahjo-fcwk.23). A path in a send's result opens at the line it
/// names.
#[gpui::test]
fn a_path_in_a_prompt_or_its_result_opens_in_files_on_its_node(cx: &mut TestAppContext) {
    let running = serve(move || async move {
        let prompts = ahjo_testkit::fresh_dir("scheduled-path").join("prompts");
        std::fs::create_dir_all(&prompts).unwrap();
        // Daily at 10 UTC, its last send failed on a file.
        std::fs::write(
            prompts.join("tsk_report.json"),
            r#"{"id":"tsk_report","name":"report",
                "prompt":"/srv/ops/report.md: read it, then /review it.",
                "targets":[{"sessionName":"alpha"}],
                "schedule":{"type":"cron","expression":"0 10 * * *","timezone":"UTC"},
                "enabled":true,"paused":false,"createdAt":"2026-06-27T14:00:00Z",
                "updatedAt":"2026-06-27T14:00:00Z",
                "recentRuns":[{"id":"run1","trigger":"schedule","status":"error",
                    "startedAt":"2026-06-28T10:00:00Z","finishedAt":"2026-06-28T10:00:01Z",
                    "message":"/tmp/ops/out.txt:3 could not be written"}]}"#,
        )
        .unwrap();
        let config = format!("[scheduled]\ndir = {prompts:?}\n");
        let areas: &[Listing] = &[ahjo_testkit::sessions::LISTING, ahjo_scheduled::LISTING];
        let node = Node::start(areas, &config).await.expect("a node");
        let fakes = node.fake_sessions();
        fakes.add("alpha");
        Started::new(
            node,
            Fixture {
                prompt: "tsk_report".into(),
                fakes: Some(fakes),
            },
        )
    });
    let asked = Asked::default();
    cx.update(|cx| cx.set_global(asked.clone()));
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let settings = settings_dir("path").join("app.json");
    std::fs::create_dir_all(settings_dir("path")).expect("a folder");
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_scheduled_app::build, toy_files],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    until(cx, "the link to open", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    until(cx, "the Operations page to show", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("scheduled")
    });
    click(cx, "operations-on");
    let send: &'static str = format!("occurrence-{}-Coming", running.prompt).leak();
    until(cx, "one of its sends", |cx| cx.debug_bounds(send).is_some());
    click(cx, send);
    let was = {
        until(cx, "its words", |cx| {
            cx.debug_bounds("prompt-text").is_some()
        });
        cx.debug_bounds("prompt-text").unwrap()
    };
    // Its words begin with the path; `/review` after it is no link.
    press_link(cx, "prompt-text", &asked);
    assert_eq!(asked.len(), 1);
    assert_eq!(
        asked.last().unwrap(),
        ahjo_app_kit::Ask::OpenPath {
            node: ahjo_core::NodeId(running.id.clone()),
            path: "/srv/ops/report.md".into(),
            beside: true,
        }
    );
    until(cx, "the panel beside the week", |cx| {
        cx.debug_bounds("panel-right").is_some()
    });
    until(cx, "the card by its send where it went", |cx| {
        let (Some(send), Some(outline)) = (cx.debug_bounds(send), cx.debug_bounds("popup-origin"))
        else {
            return false;
        };
        send.contains(&outline.center())
    });
    let words = cx.debug_bounds("prompt-text").unwrap();
    assert_ne!(words.origin, was.origin, "the card moved with its send");

    // The failed send's result names a file and its line.
    press_link(cx, "prompt-result-0", &asked);
    assert_eq!(
        asked.last().unwrap(),
        ahjo_app_kit::Ask::Reveal {
            what: "path".into(),
            id: "/tmp/ops/out.txt".into(),
            node: Some(ahjo_core::NodeId(running.id.clone())),
            part: Some("3".into()),
            beside: true,
        }
    );
}

/// From a send's line the session it went to opens beside the page by one
/// key, or by its own button where the send reached several; one that has
/// closed since is said, and the session that took its name is not opened
/// (ahjo-t7lk). The keyboard alone finds a paused send and its card
/// (ahjo-9vgc).
#[gpui::test]
fn a_send_opens_the_session_it_went_to_and_no_other(cx: &mut TestAppContext) {
    let running = serve(move || async move {
        let prompts = ahjo_testkit::fresh_dir("scheduled-sent").join("prompts");
        std::fs::create_dir_all(&prompts).unwrap();
        let config = format!("[scheduled]\ndir = {prompts:?}\n");
        let areas: &[Listing] = &[ahjo_testkit::sessions::LISTING, ahjo_scheduled::LISTING];
        let node = Node::start(areas, &config).await.expect("a node");
        let fakes = node.fake_sessions();
        fakes.add("alpha");
        let made = node
            .call(
                "scheduled_create",
                json!({"name": "daily", "prompt": "hi", "sessions": ["alpha"],
                       "cron": "0 12 * * *", "timezone": "UTC"}),
            )
            .await
            .expect("a prompt");
        let prompt = made["scheduled_prompt"]["id"].as_str().unwrap().to_owned();
        node.call("scheduled_send", json!({"id": prompt}))
            .await
            .expect("sent to one");
        node.call("scheduled_pause", json!({"id": prompt}))
            .await
            .expect("paused");
        Started::new(
            node,
            Fixture {
                prompt,
                fakes: Some(fakes),
            },
        )
    });
    let fakes = running.fakes.clone().unwrap();
    let alpha = sent_to(&running.url, &running.prompt);
    let asked = Asked::default();
    cx.update(|cx| cx.set_global(asked.clone()));
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let settings = settings_dir("sent").join("app.json");
    std::fs::create_dir_all(settings_dir("sent")).expect("a folder");
    let url = running.url.clone();
    let (_shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_scheduled_app::build, toy_files],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    // Next week holds only its paused sends: the keyboard goes to the
    // first and opens its card.
    let paused: &'static str = format!("occurrence-{}-Paused", running.prompt).leak();
    until(cx, "the page", |cx| {
        cx.debug_bounds("operations-on").is_some()
    });
    click(cx, "operations-on");
    until(cx, "next week's sends", |cx| {
        cx.debug_bounds(paused).is_some()
    });
    let mark: &'static str = format!("paused-mark-{}", running.prompt).leak();
    assert!(cx.debug_bounds(mark).is_some());
    // The agenda in a low window: Down brings the last day's send, which
    // was out of view, into it.
    let room = cx.update(|window, _| window.viewport_size());
    cx.simulate_keystrokes("a");
    cx.simulate_resize(gpui::size(room.width, gpui::px(420.)));
    let last_shows = |cx: &mut VisualTestContext| {
        let list = cx.debug_bounds("operations-agenda-list").unwrap();
        // The last row drawn is the one a selector they share answers.
        let row = cx.debug_bounds("agenda-daily").unwrap();
        list.top() <= row.top() && row.bottom() <= list.bottom()
    };
    until(cx, "the agenda", |cx| {
        cx.debug_bounds("agenda-daily").is_some()
    });
    assert!(!last_shows(cx));
    cx.simulate_keystrokes("down down down down down down down");
    cx.run_until_parked();
    let at = |cx: &mut VisualTestContext, s| cx.debug_bounds(s);
    let drawn = (at(cx, "operations-agenda-list"), at(cx, "agenda-daily"));
    assert!(last_shows(cx), "the last send in view: {drawn:?}");
    cx.simulate_resize(room);
    // The send with the keyboard goes as the view and the week change: the
    // page still hears its keys.
    cx.simulate_keystrokes("a down right right left");
    until(cx, "the week after next", |cx| {
        cx.debug_bounds(paused).is_some()
    });
    // Up at the first stays on it, not off to another control.
    cx.simulate_keystrokes("down up up enter");
    // A press is taken as the key is let go.
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").unwrap(),
    });
    until(cx, "its card, by the keyboard", |cx| {
        cx.debug_bounds("card-pressed").is_some()
    });

    let open: &'static str = "send-open-0-:alpha";
    until(cx, "the send's session", |cx| {
        cx.debug_bounds(open).is_some()
    });
    cx.simulate_keystrokes("o");
    until(cx, "the session asked for", |_| asked.len() == 1);
    assert_eq!(
        asked.last().unwrap(),
        ahjo_app_kit::Ask::Reveal {
            what: "session".into(),
            id: alpha,
            node: Some(ahjo_core::NodeId(running.id.clone())),
            part: None,
            beside: true,
        }
    );

    fakes.close("alpha");
    fakes.add("alpha");
    click(cx, open);
    until(cx, "it said to have closed", |cx| {
        cx.debug_bounds("scheduled-banner-Not opened: the session alpha it went to has closed")
            .is_some()
    });
    assert_eq!(asked.len(), 1, "the other alpha is not opened");

    // The card closed, the page hears its keys again.
    let today = jiff::Zoned::now().date();
    let monday = today - jiff::Span::new().days(today.weekday().to_monday_zero_offset());
    // The keys above left it two weeks on from this one.
    let third = monday + jiff::Span::new().days(21);
    let head: &'static str = format!("calendar-day-{third}").leak();
    assert!(cx.debug_bounds(head).is_none());
    cx.simulate_keystrokes("escape right");
    until(cx, "the week after it, by its key", |cx| {
        cx.debug_bounds("card-pressed").is_none() && cx.debug_bounds(head).is_some()
    });
}

/// The node-wide id of the session the prompt's newest send went to.
fn sent_to(url: &str, prompt: &str) -> String {
    let shown = cli_call(url, &["show", prompt]);
    let send = shown["scheduled_prompt"]["recent_sends"][0]["id"]
        .as_str()
        .expect("a send")
        .to_owned();
    let found = cli_call(url, &["show-session", prompt, &send, "alpha"]);
    found["session"].as_str().expect("its session").to_owned()
}
