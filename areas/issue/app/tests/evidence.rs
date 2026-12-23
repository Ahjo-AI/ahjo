//! A report carries what the window showed: the user opens a page
//! and a panel, presses Ctrl+Shift+F12, and the window
//! freezes in the pin layer (ADR 0008). He drops a pin, types a title and
//! files; the issue names the pin, the page, the panel and the sessions
//! shown, never what a session says, and points to the window's picture on the node,
//! and the frozen window goes away. Removed, nothing goes with it. Where
//! the window shows a session in a private workspace, the report says only
//! that and carries no picture; one merely focused, on a page not shown or
//! behind another program's window, takes nothing away (ADR 0008). Linux and macOS
//! only; skips without tmux unless AHJO_REQUIRE_TMUX is set.
#![cfg(unix)]
use ahjo_app_kit::ask::Ask;
use ahjo_app_kit::capture::Picture;
use ahjo_app_kit::panel::{Panel, PanelView};
use ahjo_app_kit::{Error, Host, Mounted, Page, mount};
use ahjo_core::NodeId;
use ahjo_node_kit::{Built, Listing, Setup};
use ahjo_testkit::app::{Served, Started, serve, until};
use ahjo_testkit::node::Node;
use ahjo_testkit::tmux::{Server, eventually, session_text};
use gpui::{
    AnyElement, App, Context, IntoElement, Render, TestAppContext, Window, div, prelude::*,
};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

static BD: OnceLock<String> = OnceLock::new();
fn build_work(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_issue::build_with(
        setup,
        ahjo_issue::Bd::new(BD.get().unwrap()),
        ahjo_issue::Gh::new("gh-is-not-used"),
    )
}
const WORK: Listing = Listing {
    build: &build_work,
    ..ahjo_issue::LISTING
};
const AREAS: &[Listing] = &[ahjo_terminals::LISTING, ahjo_files::LISTING, WORK];

struct Toy;
impl Page for Toy {
    const ID: &'static str = "toy";
    const TITLE: &'static str = "Toy";
}
impl Render for Toy {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().child("Toy")
    }
}
fn toy(host: Host, window: &mut Window, cx: &mut App) -> Mounted {
    mount(host, window, cx, |_, _, _| Toy)
}

/// What the toy page shows in the panel.
struct Notes;
impl Render for Notes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child("Notes")
    }
}
impl PanelView for Notes {
    fn head(&mut self, _: &mut Window, _: &mut Context<Self>) -> AnyElement {
        div().child("Notes").into_any_element()
    }
}

/// gpui's test platform has no pixels: the window is a small picture.
fn picture(_: &Window) -> Result<Picture, Error> {
    Ok(Picture {
        rgba: [40, 44, 52, 255].repeat(4 * 3),
        width: 4,
        height: 3,
    })
}

struct Fixture {
    /// The list naming the private workspaces.
    private: PathBuf,
    /// The Beads store the fake bd files into.
    store: PathBuf,
    /// The process id of the terminals' tmux server.
    tmux: String,
}

/// A process held still, let go on when dropped.
struct Held(String);
impl Held {
    fn still(pid: &str) -> Self {
        signal("-STOP", pid);
        Self(pid.into())
    }
}
impl Drop for Held {
    fn drop(&mut self) {
        signal("-CONT", &self.0);
    }
}
fn signal(name: &str, pid: &str) {
    let sent = std::process::Command::new("kill")
        .args([name, pid])
        .status();
    assert!(sent.is_ok_and(|s| s.success()), "kill {name} {pid}");
}

/// What the private session printed: no report may carry it.
const PRIVATE_WORDS: &str = "the-private-words";
/// The private session's name: no report may name it.
const PRIVATE_SESSION: &str = "quiet-one";

/// A node with a session `alpha` that printed a line, a session
/// [`PRIVATE_SESSION`] in a private workspace that printed
/// [`PRIVATE_WORDS`], files for drops, and a project whose bd is a fake
/// writing each issue into its store. The private workspaces are named in
/// a list of the shape Context Citadel shares.
fn start() -> Option<Served<Fixture>> {
    let tmux = Server::start_in("issue-report-evidence")?;
    Some(serve(move || async move {
        let store = tmux.dir().join("project");
        std::fs::create_dir_all(store.join(".beads")).unwrap();
        std::fs::write(store.join(".beads/prefix"), "evidence").unwrap();
        let bd = tmux.dir().join("fake-bd");
        ahjo_testkit::tmux::write_script(
            &bd,
            include_str!("../../node/tests/fixtures/work/fake-bd.sh"),
        );
        BD.set(bd.display().to_string()).unwrap();
        tmux.new_session("alpha", 80, 24);
        tmux.run(&[
            "send-keys",
            "-t",
            "alpha",
            "echo the-panel-will-not-close",
            "Enter",
        ]);
        let retreat = tmux.dir().join("retreat");
        std::fs::create_dir_all(retreat.join("work")).unwrap();
        let list = tmux.dir().join("private-workspaces.json");
        std::fs::write(
            &list,
            serde_json::json!({"roots": [{"path": retreat, "why": "private"}]}).to_string(),
        )
        .unwrap();
        let folder = retreat.join("work").display().to_string();
        tmux.run(&[
            "new-session",
            "-d",
            "-s",
            PRIVATE_SESSION,
            "-c",
            &folder,
            "-x",
            "80",
            "-y",
            "24",
            &format!("echo {PRIVATE_WORDS}; exec sh"),
        ]);
        let config = format!(
            "[terminals]\nsocket = {:?}\nprivate_workspaces = {:?}\n[files]\nroots = [{:?}]\ndrops = {:?}\n[issue]\nprojects = [{:?}]\n",
            tmux.socket_path(),
            list,
            tmux.dir(),
            tmux.dir().join("drops"),
            format!("beads {}", store.display()),
        );
        let node = Node::start(AREAS, &config).await.expect("a node");
        let sessions = node.sessions();
        eventually("alpha's echo", || {
            session_text(sessions.as_ref(), "alpha")?
                .contains("\nthe-panel-will-not-close")
                .then_some(())
        })
        .await;
        eventually("the private session's words", || {
            session_text(sessions.as_ref(), PRIVATE_SESSION)?
                .contains(PRIVATE_WORDS)
                .then_some(())
        })
        .await;
        Started::new(
            node,
            Fixture {
                private: list,
                store,
                tmux: tmux.run(&["display-message", "-p", "#{pid}"]).trim().into(),
            },
        )
        .then(move || drop(tmux))
    }))
}

fn filed(store: &std::path::Path, n: usize) -> String {
    std::fs::read_to_string(store.join(format!(".beads/evidence-{n}/description")))
        .expect("the issue was filed")
}

/// The title the `n`th issue was filed under.
fn filed_title(store: &std::path::Path, n: usize) -> String {
    std::fs::read_to_string(store.join(format!(".beads/evidence-{n}/title"))).unwrap()
}

/// The type the `n`th issue was filed as.
fn filed_type(store: &std::path::Path, n: usize) -> String {
    std::fs::read_to_string(store.join(format!(".beads/evidence-{n}/type"))).unwrap()
}

/// The pin layer the report opened in, once it shows the report box.
fn layer(cx: &mut gpui::VisualTestContext) -> gpui::VisualTestContext {
    until(cx, "the frozen window", |cx| cx.windows().len() == 2);
    let shell = cx.update(|window, _| window.window_handle());
    let window = cx
        .windows()
        .into_iter()
        .find(|w| *w != shell)
        .expect("the pin layer's window");
    let mut layer = gpui::VisualTestContext::from_window(window, cx);
    until(&mut layer, "the pin layer", |cx| {
        cx.debug_bounds("pin-layer").is_some()
    });
    layer
}

/// Points at a spot on the frozen window, which opens the report box.
fn pin(layer: &mut gpui::VisualTestContext) {
    layer.simulate_click(
        gpui::point(gpui::px(120.), gpui::px(200.)),
        gpui::Modifiers::none(),
    );
    until(layer, "the report box beside the pin", |cx| {
        cx.debug_bounds("pin-0").is_some() && cx.debug_bounds("report-goes").is_some()
    });
}

/// Picks the first project from the line that says where the report goes,
/// with the keys: the list opens with it lit and Enter takes it, which
/// gives the keyboard back to the text.
fn to_project(layer: &mut gpui::VisualTestContext) {
    let point = layer.debug_bounds("report-goes").unwrap().center();
    layer.simulate_click(point, gpui::Modifiers::none());
    until(layer, "the project list", |cx| {
        cx.debug_bounds("report-pick").is_some()
    });
    layer.simulate_keystrokes("enter");
    until(layer, "the list put away", |cx| {
        cx.debug_bounds("report-pick").is_none()
    });
}

fn file_report(
    cx: &mut gpui::VisualTestContext,
    input_cx: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<ahjo_app_shell::Shell>,
    input: &str,
) {
    input_cx.simulate_input(input);
    input_cx.simulate_keystrokes("ctrl-enter");
    said(cx, shell, "Filed evidence-");
}

/// Waits for the status line to say what starts with `words`, and clears it.
fn said(
    cx: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<ahjo_app_shell::Shell>,
    words: &str,
) {
    until(cx, words, |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub()
                .read(cx)
                .frame
                .read(cx)
                .status
                .as_ref()
                .is_some_and(|s| s.text.starts_with(words))
        })
    });
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |h, cx| {
            h.frame.update(cx, |f, cx| {
                f.status = None;
                cx.notify();
            })
        })
    });
}

#[gpui::test]
fn a_report_names_the_page_panel_and_session_and_points_to_the_picture(cx: &mut TestAppContext) {
    let Some(running) = start() else {
        assert!(
            std::env::var_os("AHJO_REQUIRE_TMUX").is_none(),
            "AHJO_REQUIRE_TMUX is set but tmux did not start"
        );
        return;
    };
    let settings = ahjo_testkit::fresh_dir("ahjo-report-evidence-settings");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        let shell = ahjo_app_shell::start(
            &[toy, ahjo_terminals_app::build, ahjo_issue_app::build],
            Some(url),
            Some(settings.join("app.json")),
            window,
            cx,
        );
        shell.hub().update(cx, |hub, _| {
            hub.build = "0.0.1+test";
            hub.capture = picture;
        });
        shell
    });
    until(cx, "link", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == ahjo_app_kit::link::client::LinkState::Open
        })
    });
    // Alpha is focused on the Sessions page; then the toy page shows, with
    // its notes in the panel.
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()));
    focus(cx, &host, &running.id, "alpha", false);
    show_toy(cx, &host);
    until(cx, "the panel", |cx| {
        cx.debug_bounds("panel-close").is_some()
    });

    // Picked in the Keys panel, the report waits until the window has been
    // shown without that panel, so its picture does not show it.
    cx.simulate_keystrokes("ctrl-shift-k");
    until(cx, "the Keys panel", |cx| {
        cx.debug_bounds("keys-row-Report an issue").is_some()
    });
    cx.simulate_input("report an issue");
    cx.simulate_keystrokes("enter");
    assert!(cx.debug_bounds("keys-row-Report an issue").is_none());
    for _ in 0..2 {
        assert_eq!(cx.windows().len(), 1, "no picture is taken yet");
        cx.update(|window, cx| window.simulate_next_frame(cx));
        cx.run_until_parked();
    }
    let mut frozen = layer(cx);
    pin(&mut frozen);
    to_project(&mut frozen);
    file_report(cx, &mut frozen, &shell, "This panel will not close");
    gone(cx);

    let text = filed(&running.store, 1);
    for named in [
        "Pin 1: the spot at",
        "Page: toy",
        "Panel: toy/notes (open)",
        "App: ahjo-swarm 0.0.1+test",
        &format!("Node: {} at {}", running.id, running.url),
        "Sessions shown: none",
    ] {
        assert!(text.contains(named), "the report names {named:?}:\n{text}");
    }
    assert_eq!(filed_type(&running.store, 1), "task", "a task by default");
    let picture = text
        .lines()
        .find_map(|l| l.strip_prefix("Screenshot: "))
        .and_then(|l| l.split(" (").next())
        .unwrap_or_else(|| panic!("the report points to a picture:\n{text}"));
    let bytes = std::fs::read(picture).expect("the picture is on the node");
    assert!(
        bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
        "{picture} is a PNG"
    );
    // The node keeps the report whole, in a folder of its own.
    let folder = std::path::Path::new(picture).parent().unwrap();
    assert!(
        picture.ends_with("screen.png") && folder.join("report.json").is_file(),
        "{picture} is in the report's folder"
    );
    let facts = std::fs::read_to_string(folder.join("report.json")).unwrap();
    for kept in [&text, &facts] {
        assert!(
            !kept.contains("the-panel-will-not-close"),
            "no conversation's text is kept:\n{kept}"
        );
    }
    assert!(
        text.contains(&format!("Report: {}", folder.display())),
        "the issue names the folder:\n{text}"
    );

    // With no project picked, Enter lists the projects instead of
    // filing: a report always reaches a project (ADR 0008). Nothing is
    // kept until one is taken; then Enter files it there.
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    frozen.simulate_input("Something is off here");
    frozen.simulate_keystrokes("enter");
    until(&mut frozen, "the project list", |cx| {
        cx.debug_bounds("report-pick").is_some()
    });
    let kept = |folder: &std::path::Path| -> usize {
        std::fs::read_dir(folder.parent().unwrap())
            .unwrap()
            .filter_map(|e| std::fs::read_to_string(e.ok()?.path().join("report.json")).ok())
            .filter(|facts| facts.contains("Something is off here"))
            .count()
    };
    assert_eq!(kept(folder), 0, "nothing is kept before a project is taken");
    frozen.simulate_keystrokes("enter");
    until(&mut frozen, "the list put away", |cx| {
        cx.debug_bounds("report-pick").is_none()
    });
    file_report(cx, &mut frozen, &shell, "");
    gone(cx);
    assert_eq!(kept(folder), 1, "the report is kept on the node");
    assert!(
        filed(&running.store, 2)
            .contains(&format!("Report: {}", folder.parent().unwrap().display())),
        "and filed in the project"
    );

    // Escape gives the window back and files nothing.
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    frozen.simulate_input("Never mind");
    frozen.simulate_keystrokes("escape");
    gone(cx);
    assert!(
        !running.store.join(".beads/evidence-3").exists(),
        "Escape filed nothing"
    );

    // Escape before any pin does the same, and the report opens again
    // after, with nothing of what was put away (ahjo-35lo): the next one
    // filed holds its own words only.
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    frozen.simulate_keystrokes("escape");
    gone(cx);
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    frozen.simulate_input("Dropped as well");
    frozen.simulate_keystrokes("escape");
    gone(cx);

    // Where the app can read the screen, the report stands on the monitor
    // and names the window under the pin.
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |hub, _| hub.capture_screen = screen)
    });
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    to_project(&mut frozen);
    file_report(cx, &mut frozen, &shell, "The label is cut off");
    let text = filed(&running.store, 3);
    assert!(
        text.contains("Pin 1: the spot at 120,200, on Korpi - Google Chrome (chrome.exe)"),
        "the report names the window under the pin:\n{text}"
    );
    for put_away in ["Never mind", "Dropped as well"] {
        assert!(!text.contains(put_away), "{put_away:?} came back:\n{text}");
    }
    gone(cx);

    // A session in a private workspace focused, on a page that is not
    // shown: the picture shows nothing of it, and goes (ahjo-qcuw).
    focus(cx, &host, &running.id, PRIVATE_SESSION, true);
    show_toy(cx, &host);
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |hub, _| hub.capture_screen = own_screen)
    });
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    to_project(&mut frozen);
    assert!(frozen.debug_bounds("report-no-picture").is_none());
    file_report(cx, &mut frozen, &shell, "The toy is off");
    gone(cx);
    let text = filed(&running.store, 4);
    assert!(text.contains("screen.png"), "the picture goes:\n{text}");
    assert!(text.contains("Sessions shown: none"), "{text}");
    assert!(!text.contains(PRIVATE_SESSION), "{text}");

    // The Sessions page shows it, behind another program's window that
    // covers the app: the picture is of that program, and goes.
    focus(cx, &host, &running.id, PRIVATE_SESSION, true);
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |hub, _| hub.capture_screen = covered)
    });
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    to_project(&mut frozen);
    file_report(cx, &mut frozen, &shell, "The game is off");
    gone(cx);
    let text = filed(&running.store, 5);
    assert!(text.contains("screen.png"), "the picture goes:\n{text}");
    assert!(!text.contains(PRIVATE_SESSION), "{text}");

    // The app's own window shows it: the box says the picture is left out
    // and the report says only why. Its name, its lines and the picture
    // stay out of the issue and of what the node keeps (ahjo-dgkg).
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |hub, _| hub.capture_screen = own_screen)
    });
    // Pictures go to the node's drops first, then into the report.
    let drops = running.store.parent().unwrap().join("drops");
    let dropped = || std::fs::read_dir(&drops).map_or(0, |d| d.count());
    let dropped_before = dropped();
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    until(&mut frozen, "the box says no picture goes", |cx| {
        cx.debug_bounds("report-no-picture").is_some()
    });
    to_project(&mut frozen);
    file_report(cx, &mut frozen, &shell, "Something about a session");
    gone(cx);
    let text = filed(&running.store, 6);
    for named in [
        "Sessions shown: a session in a private workspace, not named",
        "Screenshot: left out, it shows a session in a private workspace",
        "Pin 1: the spot at",
    ] {
        assert!(text.contains(named), "the report says {named:?}:\n{text}");
    }
    let report = text
        .lines()
        .find_map(|l| l.strip_prefix("Report: "))
        .map(std::path::PathBuf::from)
        .expect("the issue names the report's folder");
    let facts = std::fs::read_to_string(report.join("report.json")).unwrap();
    for kept in [&text, &facts] {
        assert!(
            !kept.contains(PRIVATE_WORDS) && !kept.contains(PRIVATE_SESSION),
            "nothing of the private session is kept:\n{kept}"
        );
    }
    let pictures: Vec<_> = std::fs::read_dir(&report)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|x| x == "png"))
        .collect();
    assert!(pictures.is_empty(), "no picture is kept: {pictures:?}");
    assert_eq!(dropped(), dropped_before, "no picture was sent to the node");

    // A session shown that is not private is named, and the picture goes.
    focus(cx, &host, &running.id, "alpha", false);
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    to_project(&mut frozen);
    file_report(cx, &mut frozen, &shell, "Something about alpha");
    gone(cx);
    let text = filed(&running.store, 7);
    assert!(text.contains("screen.png"), "the picture goes:\n{text}");
    let shown = format!("Sessions shown: alpha on node {}", running.id);
    assert!(text.contains(&shown), "{text}");

    // A system that does not say which windows show: the app's may, so the
    // session is checked all the same, and named as one that may show.
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |hub, _| hub.capture_screen = unnamed)
    });
    for (n, private) in [(8, false), (9, true)] {
        let name = if private { PRIVATE_SESSION } else { "alpha" };
        focus(cx, &host, &running.id, name, private);
        cx.simulate_keystrokes("ctrl-shift-f12");
        let mut frozen = layer(cx);
        pin(&mut frozen);
        to_project(&mut frozen);
        file_report(cx, &mut frozen, &shell, "Something on X11");
        gone(cx);
        let text = filed(&running.store, n);
        assert_eq!(text.contains("screen.png"), !private, "{text}");
        assert!(!text.contains(PRIVATE_SESSION), "{text}");
        let said = match private {
            true => "Screenshot: left out, it may show a session in a private workspace",
            false => "Sessions that may show: alpha on node",
        };
        assert!(text.contains(said), "{text}");
    }
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |hub, _| hub.capture_screen = own_screen)
    });
    focus(cx, &host, &running.id, "alpha", false);

    // Its folder becomes private with no word to the app yet: the node is
    // asked again as the report opens, and says so (ahjo-l7r2).
    let everywhere = serde_json::json!({"roots": [{"path": "/", "why": "private"}]});
    std::fs::write(&running.private, everywhere.to_string()).unwrap();
    let later = std::time::SystemTime::now() + Duration::from_secs(5);
    std::fs::File::options()
        .write(true)
        .open(&running.private)
        .and_then(|list| list.set_modified(later))
        .unwrap();
    let dropped_before = dropped();
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    to_project(&mut frozen);
    file_report(cx, &mut frozen, &shell, "Something about alpha again");
    gone(cx);
    let text = filed(&running.store, 10);
    assert!(
        text.contains("Screenshot: left out, it shows a session in a private workspace"),
        "{text}"
    );
    assert!(!text.contains("alpha on node"), "{text}");
    assert_eq!(dropped(), dropped_before, "no picture was sent to the node");
    // The node tells every app, with nothing else changed.
    let sessions = cx
        .update(|_, cx| host.model::<ahjo_terminals_contract::SessionList>(cx))
        .unwrap();
    until(cx, "alpha listed as private", |cx| {
        sessions.read_with(cx, |list, _| {
            (list.sessions.iter()).any(|s| s.name == "alpha" && s.private == Some(true))
        })
    });

    // Text only: no pin, window metadata, screenshot or terminal history.
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut plain = layer(cx);
    let button = plain.debug_bounds("without-screenshot").unwrap().center();
    plain.simulate_click(button, gpui::Modifiers::none());
    until(&mut plain, "text report", |cx| {
        cx.debug_bounds("report-goes").is_some()
    });
    assert!(plain.debug_bounds("pin-0").is_none());
    to_project(&mut plain);
    let feature = plain.debug_bounds("report-kind-feature").unwrap().center();
    plain.simulate_click(feature, gpui::Modifiers::none());
    // The text has the keyboard again after the choice.
    file_report(cx, &mut plain, &shell, "Just my words");
    assert_eq!(filed_type(&running.store, 11), "feature");
    let text = filed(&running.store, 11);
    let path = std::path::Path::new(text.trim().strip_prefix("Report: ").unwrap());
    let facts = std::fs::read_to_string(path.join("report.json")).unwrap();
    let report: serde_json::Value = serde_json::from_str(&facts).unwrap();
    assert_eq!(report["text"], "Just my words");
    assert_eq!(report["evidence"], "");
    assert_eq!(report["type"], "feature");
    assert_eq!(report["pins"], serde_json::json!([]));
    assert!(!path.join("screen.png").exists());
    assert!(!path.join("pin-1.png").exists());
    gone(cx);

    // Put away while its node has yet to say whether what it shows is
    // private, a report is not filed, and the status line says so.
    let held = Held::still(&running.tmux);
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    to_project(&mut frozen);
    frozen.simulate_input("Closed too soon");
    frozen.simulate_keystrokes("ctrl-enter");
    frozen.simulate_keystrokes("escape");
    until(cx, "the report said not to be filed", |cx| {
        shell.read_with(cx, |s, cx| {
            let frame = s.hub().read(cx).frame.read(cx);
            (frame.status.as_ref())
                .is_some_and(|s| s.failure && s.text.starts_with("Report not filed: "))
        })
    });
    drop(held);
    gone(cx);
    assert!(!running.store.join(".beads/evidence-12").exists());

    // While it files, the raven has the pin; refused, the pin is back and
    // Enter sends the same words again (ahjo-wjk8).
    let (held, refuses) = (".beads/held", ".beads/refuses");
    let (held, refuses) = (running.store.join(held), running.store.join(refuses));
    std::fs::write(&held, "").unwrap();
    std::fs::write(&refuses, "").unwrap();
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    to_project(&mut frozen);
    frozen.simulate_input("Said once");
    frozen.simulate_keystrokes("ctrl-enter");
    until(&mut frozen, "the raven has the pin", |cx| {
        cx.debug_bounds("pin-raven-carrying").is_some() && cx.debug_bounds("pin-0").is_none()
    });
    // A click on the picture meanwhile leaves the keyboard in the text.
    frozen.simulate_click(
        gpui::point(gpui::px(700.), gpui::px(550.)),
        gpui::Modifiers::none(),
    );
    frozen.simulate_input(", twice sent");
    std::fs::remove_file(&held).unwrap();
    until(&mut frozen, "the pin is back", |cx| {
        cx.debug_bounds("pin-raven").is_some()
            && cx.debug_bounds("pin-0").is_some()
            && cx.debug_bounds("pin-raven-carrying").is_none()
    });
    std::fs::remove_file(&refuses).unwrap();
    file_report(cx, &mut frozen, &shell, "");
    gone(cx);
    assert_eq!(filed_title(&running.store, 12), "Said once, twice sent");

    // Refused after Escape from the text, the status line says so.
    std::fs::write(&held, "").unwrap();
    std::fs::write(&refuses, "").unwrap();
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    to_project(&mut frozen);
    frozen.simulate_input("Left, then refused");
    frozen.simulate_keystrokes("ctrl-enter");
    until(&mut frozen, "filing", |cx| {
        cx.debug_bounds("pin-raven-carrying").is_some()
    });
    frozen.simulate_keystrokes("escape");
    gone(cx);
    std::fs::remove_file(&held).unwrap();
    said(cx, &shell, "Report not filed: ");
    std::fs::remove_file(&refuses).unwrap();

    // Escape while it files gives the window back at once. The answer that
    // comes after leaves the report opened since alone.
    std::fs::write(&held, "").unwrap();
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    to_project(&mut frozen);
    frozen.simulate_input("Left while filing");
    frozen.simulate_keystrokes("ctrl-enter");
    until(&mut frozen, "filing", |cx| {
        cx.debug_bounds("pin-raven-carrying").is_some()
    });
    frozen.simulate_keystrokes("escape");
    gone(cx);
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut newer = layer(cx);
    pin(&mut newer);
    to_project(&mut newer);
    newer.simulate_input("The newer one");
    std::fs::remove_file(&held).unwrap();
    said(cx, &shell, "Filed evidence-13");
    assert_eq!(cx.windows().len(), 2, "the newer report stays open");
    file_report(cx, &mut newer, &shell, " stays");
    gone(cx);
    assert_eq!(filed_title(&running.store, 13), "Left while filing");
    assert_eq!(filed_title(&running.store, 14), "The newer one stays");
}

/// Focuses `name` on the Sessions page as a reveal does, once its node lists
/// it with its folder known and `private` as expected.
fn focus(cx: &mut gpui::VisualTestContext, host: &Host, node: &str, name: &str, private: bool) {
    let sessions = cx
        .update(|_, cx| host.model::<ahjo_terminals_contract::SessionList>(cx))
        .unwrap();
    let listed = |cx: &mut gpui::VisualTestContext| {
        sessions.read_with(cx, |list, _| {
            list.sessions
                .iter()
                .find(|s| s.node == node && s.name == name)
                .cloned()
        })
    };
    until(cx, "the session listed with its folder", |cx| {
        listed(cx).is_some_and(|s| s.cwd.is_some())
    });
    assert_eq!(listed(cx).unwrap().private, Some(private), "{name} private");
    cx.update(|_, cx| {
        host.for_page("toy", &[])
            .ask(
                Ask::Reveal {
                    what: "session".into(),
                    id: name.into(),
                    node: Some(NodeId(node.into())),
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap();
    });
    until(cx, "the session focused", |cx| {
        sessions.read_with(cx, |list, _| {
            list.focused.as_ref().is_some_and(|f| f.name == name)
        })
    });
}

/// Shows the toy page, with its notes in the panel.
fn show_toy(cx: &mut gpui::VisualTestContext, host: &Host) {
    let point = cx.debug_bounds("tab-toy").expect("the toy's tab").center();
    cx.simulate_click(point, gpui::Modifiers::none());
    let toy = host.for_page("toy", &[]);
    cx.update(|_, cx| {
        let notes = cx.new(|_| Notes);
        toy.show_panel(Panel::new("notes", notes), cx);
    });
}

/// A monitor with another program's window on it, as a platform's capture
/// would give.
fn screen(_: &App) -> Result<ahjo_app_kit::capture::Screen, Error> {
    monitor(&[("Korpi - Google Chrome", "chrome.exe")])
}

/// One with the app's window alone.
fn own_screen(_: &App) -> Result<ahjo_app_kit::capture::Screen, Error> {
    monitor(&[(OWN, "ahjo-swarm.exe")])
}

/// One with another program's window over the app's.
fn covered(_: &App) -> Result<ahjo_app_kit::capture::Screen, Error> {
    monitor(&[
        ("Korpi - Google Chrome", "chrome.exe"),
        (OWN, "ahjo-swarm.exe"),
    ])
}

/// One of a system that names no windows, as X11.
fn unnamed(_: &App) -> Result<ahjo_app_kit::capture::Screen, Error> {
    Ok(ahjo_app_kit::capture::Screen {
        display: None,
        names_windows: false,
        ..monitor(&[])?
    })
}

const OWN: &str = "Ahjo Swarm";

/// A monitor filled by each of these windows, by title and program, the
/// front one first.
fn monitor(
    windows: &[(&'static str, &'static str)],
) -> Result<ahjo_app_kit::capture::Screen, Error> {
    let bounds = gpui::Bounds {
        origin: gpui::point(gpui::px(0.), gpui::px(0.)),
        size: gpui::size(gpui::px(800.), gpui::px(600.)),
    };
    let windows: Vec<_> = (windows.iter())
        .map(|(title, program)| ahjo_app_kit::pin_layer::Shown {
            bounds,
            title: (*title).into(),
            program: (*program).into(),
            project: None,
            is_own: *title == OWN,
            is_solid: true,
        })
        .collect();
    Ok(ahjo_app_kit::capture::Screen {
        picture: ahjo_app_kit::capture::Picture {
            rgba: vec![40; 800 * 600 * 4],
            width: 800,
            height: 600,
        },
        bounds,
        display: None,
        windows_before: windows.clone(),
        names_windows: true,
        windows,
    })
}

/// Waits for the frozen window to go. The app's clock stands still, so
/// nothing it waits for by time, the raven's flight say, holds it.
fn gone(cx: &mut gpui::VisualTestContext) {
    until(cx, "the frozen window gone", |cx| cx.windows().len() == 1);
}
