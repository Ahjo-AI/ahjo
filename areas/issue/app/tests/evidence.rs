//! A report carries what the window showed: the user opens a page
//! and a panel, presses Ctrl+Shift+F12, and the window
//! freezes in the pin layer (ADR 0008). He drops a pin, types a title and
//! files; the issue names the pin, the page, the panel and the sessions
//! shown, never what a session says, and points to the window's picture on the node,
//! and the frozen window goes away. Removed, nothing goes with it. A session
//! in a private workspace is named and pictured as any other: the user
//! decides what he files, and an area he marks goes alone (ADR 0008). Linux and macOS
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
    fn label(&self, _: &gpui::App) -> gpui::SharedString {
        "Notes".into()
    }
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
    /// The Beads store the fake bd files into.
    store: PathBuf,
}

/// What the private session printed: as of any session, no report carries
/// its text.
const PRIVATE_WORDS: &str = "the-private-words";
/// The private session's name.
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
        Started::new(node, Fixture { store }).then(move || drop(tmux))
    }))
}

/// How many issues the store holds, which is also the newest one's number:
/// the fake bd numbers them from one.
fn filed_count(store: &std::path::Path) -> usize {
    std::fs::read_to_string(store.join(".beads/count")).map_or(0, |n| n.parse().unwrap())
}

/// The newest issue's number, checked to be the only one filed since the
/// store held `last`, which moves on to it.
fn one_more(store: &std::path::Path, last: &mut usize) -> usize {
    assert_eq!(filed_count(store), *last + 1, "exactly one issue was filed");
    *last += 1;
    *last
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

/// Drags an area on the frozen window, clear of a box beside [`pin`]'s spot.
fn mark_area(layer: &mut gpui::VisualTestContext) {
    drag(layer, (600., 450.), (750., 550.));
}

/// The veil named `veil` lies over the whole frozen window: "pin-dark"
/// darkens it, "pin-light" is clear again.
fn covers(layer: &mut gpui::VisualTestContext, veil: &'static str) -> bool {
    let window = layer.debug_bounds("pin-layer");
    window.is_some() && layer.debug_bounds(veil) == window
}

/// Drags on the frozen window from one place to another.
fn drag(layer: &mut gpui::VisualTestContext, from: (f32, f32), to: (f32, f32)) {
    let at = |(x, y)| gpui::point(gpui::px(x), gpui::px(y));
    let (left, none) = (gpui::MouseButton::Left, gpui::Modifiers::none());
    layer.simulate_mouse_down(at(from), left, none);
    layer.simulate_mouse_move(at(to), left, none);
    layer.simulate_mouse_up(at(to), left, none);
    until(layer, "the report box beside the area", |cx| {
        cx.debug_bounds("report-goes").is_some() && covers(cx, "pin-dark")
    });
}

/// A picture cut from [`dense`]'s: where its first pixel stood there, and
/// its width and height.
type Cut = ((u32, u32), (u32, u32));
fn cut(path: &std::path::Path) -> Cut {
    let file = std::io::BufReader::new(std::fs::File::open(path).unwrap());
    let mut reader = png::Decoder::new(file).read_info().unwrap();
    let size = (reader.info().width, reader.info().height);
    let row = reader.next_row().unwrap().unwrap();
    let [x, y, high, _] = row.data()[..4] else {
        panic!("a pixel is four bytes")
    };
    let at = |low: u8, high: u8| u32::from(low) + 256 * u32::from(high);
    ((at(x, high >> 4), at(y, high & 15)), size)
}

/// What the node kept of the `n`th issue's report, and its pictures' names.
#[derive(Debug)]
struct KeptReport {
    pins: Vec<String>,
    evidence: String,
    files: Vec<String>,
}
fn kept_report(store: &std::path::Path, n: usize) -> KeptReport {
    let text = filed(store, n);
    let folder = (text.lines())
        .find_map(|l| l.strip_prefix("Report: "))
        .map(PathBuf::from)
        .expect("the issue names the report's folder");
    let facts = std::fs::read_to_string(folder.join("report.json")).unwrap();
    let facts: serde_json::Value = serde_json::from_str(&facts).unwrap();
    let mut files: Vec<String> = (std::fs::read_dir(&folder).unwrap())
        .map(|f| f.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".png"))
        .collect();
    files.sort();
    KeptReport {
        pins: serde_json::from_value(facts["pins"].clone()).unwrap(),
        evidence: facts["evidence"].as_str().unwrap().into(),
        files,
    }
}

/// Clicks a spot on the frozen window.
fn pin_at(layer: &mut gpui::VisualTestContext, (x, y): (f32, f32)) {
    layer.simulate_click(
        gpui::point(gpui::px(x), gpui::px(y)),
        gpui::Modifiers::none(),
    );
}

/// Points at a spot on the frozen window, which opens the report box.
fn pin(layer: &mut gpui::VisualTestContext) {
    pin_at(layer, (120., 200.));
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
) -> Vec<(u32, u32)> {
    input_cx.simulate_input(input);
    input_cx.simulate_keystrokes("ctrl-enter");
    said(cx, shell, "Filed evidence-")
}

/// Waits for the status line to say what starts with `words`, and clears it:
/// the width and height of each picture it showed.
fn said(
    cx: &mut gpui::VisualTestContext,
    shell: &gpui::Entity<ahjo_app_shell::Shell>,
    words: &str,
) -> Vec<(u32, u32)> {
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
                cx.notify();
                let shown = f.status.take().map_or(Vec::new(), |s| s.pictures);
                (shown.iter())
                    .map(|p| {
                        let png = png::Decoder::new(std::io::Cursor::new(p.bytes()));
                        let reader = png.read_info().unwrap();
                        (reader.info().width, reader.info().height)
                    })
                    .collect()
            })
        })
    })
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
    // The number of the last issue a step has accounted for, counted from
    // just before the first one here files its own.
    let mut last = filed_count(&running.store);
    file_report(cx, &mut frozen, &shell, "This panel will not close");
    gone(cx);

    let first = one_more(&running.store, &mut last);
    let text = filed(&running.store, first);
    for named in [
        "Pin 1: the spot at",
        "Page: toy",
        "Panel: toy/notes (open)",
        "App: ahjo-swarm 0.0.1+test",
        &format!("Node: {} at {}", running.id, running.url),
        "Sessions in the window: none",
    ] {
        assert!(text.contains(named), "the report names {named:?}:\n{text}");
    }
    assert_eq!(
        filed_type(&running.store, first),
        "task",
        "a task by default"
    );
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
        filed(&running.store, one_more(&running.store, &mut last))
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
    assert_eq!(filed_count(&running.store), last, "Escape filed nothing");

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
    let text = filed(&running.store, one_more(&running.store, &mut last));
    assert!(
        text.contains("Pin 1: the spot at 120,200, on Korpi - Google Chrome (chrome.exe)"),
        "the report names the window under the pin:\n{text}"
    );
    for put_away in ["Never mind", "Dropped as well"] {
        assert!(!text.contains(put_away), "{put_away:?} came back:\n{text}");
    }
    gone(cx);

    // A session in a private workspace focused, on a page that is not
    // shown: focus names nothing.
    focus(cx, &host, &running.id, PRIVATE_SESSION, true);
    show_toy(cx, &host);
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    to_project(&mut frozen);
    file_report(cx, &mut frozen, &shell, "The toy is off");
    gone(cx);
    let text = filed(&running.store, one_more(&running.store, &mut last));
    assert!(text.contains("screen.png"), "the picture goes:\n{text}");
    assert!(text.contains("Sessions in the window: none"), "{text}");

    // The window shows a session, in a private workspace or not: the
    // picture and its name go, and nothing is said of leaving anything out
    // (ahjo-qcuw).
    for (name, private) in [(PRIVATE_SESSION, true), ("alpha", false)] {
        focus(cx, &host, &running.id, name, private);
        cx.simulate_keystrokes("ctrl-shift-f12");
        let mut frozen = layer(cx);
        pin(&mut frozen);
        to_project(&mut frozen);
        file_report(cx, &mut frozen, &shell, "Something about a session");
        gone(cx);
        let text = filed(&running.store, one_more(&running.store, &mut last));
        let shown = format!("Sessions in the window: {name} on node {}", running.id);
        assert!(text.contains(&shown), "{text}");
        assert!(!text.contains("left out"), "{text}");
        assert!(!text.contains(PRIVATE_WORDS), "{text}");
        let picture = (text.lines())
            .find_map(|l| l.strip_prefix("Screenshot: "))
            .and_then(|l| l.split(" (").next())
            .unwrap_or_else(|| panic!("the report points to a picture:\n{text}"));
        let bytes = std::fs::read(picture).expect("the picture is on the node");
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "{picture}");
    }

    // Text only: no pin, window metadata, screenshot or terminal history.
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut plain = layer(cx);
    let button = plain.debug_bounds("send-note").unwrap().center();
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
    let n = one_more(&running.store, &mut last);
    assert_eq!(filed_type(&running.store, n), "feature");
    let text = filed(&running.store, n);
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
    // A click on the picture and typing meanwhile change nothing of what
    // was sent, and the text has the keyboard again after.
    frozen.simulate_click(
        gpui::point(gpui::px(700.), gpui::px(550.)),
        gpui::Modifiers::none(),
    );
    frozen.simulate_input(" and lost");
    std::fs::remove_file(&held).unwrap();
    until(&mut frozen, "the pin is back", |cx| {
        cx.debug_bounds("pin-raven").is_some()
            && cx.debug_bounds("pin-0").is_some()
            && cx.debug_bounds("pin-raven-carrying").is_none()
    });
    std::fs::remove_file(&refuses).unwrap();
    file_report(cx, &mut frozen, &shell, ", twice sent");
    gone(cx);
    let n = one_more(&running.store, &mut last);
    assert_eq!(filed_title(&running.store, n), "Said once, twice sent");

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
    said(cx, &shell, &format!("Filed evidence-{}", last + 1));
    let left = one_more(&running.store, &mut last);
    assert_eq!(cx.windows().len(), 2, "the newer report stays open");
    file_report(cx, &mut newer, &shell, " stays");
    gone(cx);
    let stays = one_more(&running.store, &mut last);
    assert_eq!(filed_title(&running.store, left), "Left while filing");
    assert_eq!(filed_title(&running.store, stays), "The newer one stays");

    // What reaches the node of the picture: where each PNG dropped was cut.
    let drops = running.store.parent().unwrap().join("drops");
    let dropped = || -> Vec<PathBuf> {
        // Each drop has a folder of its own.
        let folders = std::fs::read_dir(&drops).unwrap();
        (folders.flat_map(|f| std::fs::read_dir(f.unwrap().path()).unwrap()))
            .map(|f| f.unwrap().path())
            .collect()
    };
    let sent_since = |before: &[PathBuf]| -> Vec<Cut> {
        let new = dropped().into_iter().filter(|d| !before.contains(d));
        let mut cuts: Vec<_> = new.map(|path| cut(&path)).collect();
        cuts.sort();
        cuts
    };
    let marked: Cut = ((1200, 900), (300, 200));
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |hub, _| hub.capture_screen = dense)
    });

    // An area marked: it goes alone, cut to its edges in the screen's own
    // pixels, and no session outside it is named.
    let before = dropped();
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    mark_area(&mut frozen);
    assert!(frozen.debug_bounds("report-sends-areas").is_some());
    to_project(&mut frozen);
    let shown = file_report(cx, &mut frozen, &shell, "Only this part");
    assert_eq!(shown, [(168, 112)], "the area that was sent is shown");
    gone(cx);
    assert_eq!(sent_since(&before), [marked], "only the area is sent");
    let n = one_more(&running.store, &mut last);
    let report = kept_report(&running.store, n);
    assert_eq!(report.files, ["pin-1.png"]);
    assert_eq!(
        report.pins,
        ["Pin 1: the area 300×200 at 1200,900, picture 1 (pin-1.png)"]
    );
    let text = filed(&running.store, n);
    assert!(!text.contains("Korpi"), "no window is named:\n{text}");
    assert!(!report.evidence.contains("Sessions"), "{}", report.evidence);

    // An area takes the place of a spot: what the button says goes is all
    // that goes.
    let before = dropped();
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    assert!(frozen.debug_bounds("report-sends-whole").is_some());
    mark_area(&mut frozen);
    until(&mut frozen, "the button says only the area goes", |cx| {
        cx.debug_bounds("report-sends-areas").is_some()
    });
    to_project(&mut frozen);
    file_report(cx, &mut frozen, &shell, "This part, and there");
    gone(cx);
    assert_eq!(sent_since(&before), [marked], "only the area is sent");
    let n = one_more(&running.store, &mut last);
    let report = kept_report(&running.store, n);
    assert_eq!(report.files, ["pin-1.png"]);
    assert_eq!(
        report.pins,
        ["Pin 1: the area 300×200 at 1200,900, picture 1 (pin-1.png)"]
    );
    let text = filed(&running.store, n);
    assert!(text.contains("\nPicture 1: "), "{text}");
    assert!(!text.contains("Pin 1 close up"), "{text}");
    assert!(!text.contains("Korpi"), "no window is named:\n{text}");

    // Only a spot: the whole screen, and the spot's surroundings.
    let before = dropped();
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    pin(&mut frozen);
    to_project(&mut frozen);
    file_report(cx, &mut frozen, &shell, "There");
    gone(cx);
    assert_eq!(
        sent_since(&before),
        [((0, 0), (1600, 1200)), ((0, 160), (640, 480))]
    );
    let report = kept_report(&running.store, one_more(&running.store, &mut last));
    assert_eq!(report.files, ["pin-1.png", "screen.png"]);
    assert!(report.evidence.contains("Sessions in the window: "));

    // Without the screenshot, nothing is sent.
    let before = dropped();
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut plain = layer(cx);
    let button = plain.debug_bounds("send-note").unwrap().center();
    plain.simulate_click(button, gpui::Modifiers::none());
    until(&mut plain, "the button says only the note goes", |cx| {
        cx.debug_bounds("report-sends-note").is_some()
    });
    to_project(&mut plain);
    assert!(covers(&mut plain, "pin-dark"));
    assert!(file_report(cx, &mut plain, &shell, "Words alone").is_empty());
    gone(cx);
    assert!(sent_since(&before).is_empty());
    let report = kept_report(&running.store, one_more(&running.store, &mut last));
    assert!(report.files.is_empty() && report.pins.is_empty());
    assert_eq!(report.evidence, "");

    // The node cannot keep the area's picture: the report says so, and the
    // whole screen does not go in its place.
    let away = drops.with_extension("away");
    std::fs::rename(&drops, &away).unwrap();
    std::fs::write(&drops, "").unwrap();
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    mark_area(&mut frozen);
    to_project(&mut frozen);
    frozen.simulate_input("A part that is lost");
    frozen.simulate_keystrokes("ctrl-enter");
    said(
        cx,
        &shell,
        &format!(
            "Filed evidence-{}, pin 1's picture not kept on the node: ",
            last + 1
        ),
    );
    gone(cx);
    let report = kept_report(&running.store, one_more(&running.store, &mut last));
    assert!(report.files.is_empty(), "{report:?}");
    assert!(
        report.pins[0].contains(", its picture not kept"),
        "{report:?}"
    );
    std::fs::remove_file(&drops).unwrap();
    std::fs::rename(&away, &drops).unwrap();

    // An area and a flat drag along a line of text, refused; the click
    // between them, in the dark, adds nothing. An
    // area marked after goes with the rest when it is sent again, each
    // picture numbered by its own pin's line.
    std::fs::write(&refuses, "").unwrap();
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    mark_area(&mut frozen);
    to_project(&mut frozen);
    pin_at(&mut frozen, (120., 200.));
    drag(&mut frozen, (100., 30.), (400., 34.));
    frozen.simulate_input("Three places");
    frozen.simulate_keystrokes("ctrl-enter");
    until(&mut frozen, "the refusal", |cx| {
        cx.debug_bounds("pin-raven-carrying").is_none() && cx.debug_bounds("pin-raven").is_some()
    });
    std::fs::remove_file(&refuses).unwrap();
    drag(&mut frozen, (780., 100.), (784., 300.));
    let before = dropped();
    file_report(cx, &mut frozen, &shell, "");
    gone(cx);
    let (flat, tall): (Cut, Cut) = (((200, 44), (600, 40)), ((1544, 200), (40, 400)));
    assert_eq!(sent_since(&before), [flat, marked, tall]);
    let report = kept_report(&running.store, one_more(&running.store, &mut last));
    assert_eq!(report.files, ["pin-1.png", "pin-2.png", "pin-3.png"]);
    assert_eq!(
        report.pins,
        [
            "Pin 1: the area 300×200 at 1200,900, picture 1 (pin-1.png)",
            "Pin 2: the area 600×40 at 200,44, picture 2 (pin-2.png)",
            "Pin 3: the area 40×400 at 1544,200, picture 3 (pin-3.png)",
        ]
    );

    // Nothing goes until the user chooses, and taking the last area away
    // chooses nothing: the box goes, and Enter files nothing. A click in
    // the dark of a note does not light the screen. The whole screen then
    // goes by its button.
    let before = dropped();
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    assert!(frozen.debug_bounds("pin-report").is_none());
    mark_area(&mut frozen);
    to_project(&mut frozen);
    let middle = frozen.debug_bounds("pin-0").unwrap().center();
    let (right, none) = (gpui::MouseButton::Right, gpui::Modifiers::none());
    frozen.simulate_mouse_down(middle, right, none);
    frozen.simulate_mouse_up(middle, right, none);
    until(&mut frozen, "nothing chosen", |cx| {
        cx.debug_bounds("pin-report").is_none() && cx.debug_bounds("pin-hint").is_some()
    });
    frozen.simulate_keystrokes("enter");
    // A drag taken back to where it began chooses nothing either.
    let at = |x: f32| gpui::point(gpui::px(x), gpui::px(300.));
    let left = gpui::MouseButton::Left;
    frozen.simulate_mouse_down(at(300.), left, none);
    frozen.simulate_mouse_move(at(500.), left, none);
    assert!(covers(&mut frozen, "pin-dark"));
    frozen.simulate_mouse_move(at(302.), left, none);
    frozen.simulate_mouse_up(at(302.), left, none);
    assert!(frozen.debug_bounds("pin-report").is_none());
    assert!(covers(&mut frozen, "pin-light"));
    let button = frozen.debug_bounds("send-note").unwrap().center();
    frozen.simulate_click(button, none);
    until(&mut frozen, "only the note", |cx| {
        cx.debug_bounds("report-sends-note").is_some()
    });
    pin_at(&mut frozen, (40., 560.));
    assert!(frozen.debug_bounds("pin-0").is_none());
    assert!(frozen.debug_bounds("report-sends-note").is_some());
    let button = frozen.debug_bounds("send-whole").unwrap().center();
    frozen.simulate_click(button, none);
    until(&mut frozen, "the whole screen", |cx| {
        cx.debug_bounds("report-sends-whole").is_some()
    });
    assert!(covers(&mut frozen, "pin-light"));
    assert!(sent_since(&before).is_empty(), "nothing went meanwhile");
    frozen.simulate_input("All of it");
    let button = frozen.debug_bounds("report-sends-whole").unwrap().center();
    frozen.simulate_click(button, none);
    said(cx, &shell, &format!("Filed evidence-{}", last + 1));
    gone(cx);
    assert_eq!(sent_since(&before), [((0, 0), (1600, 1200))]);
    let n = one_more(&running.store, &mut last);
    assert!(kept_report(&running.store, n).pins.is_empty());

    // A mark taken away while it is held stays away, and leaves the others
    // as they are; with the last one gone, Escape still leaves.
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    mark_area(&mut frozen);
    drag(&mut frozen, (100., 30.), (400., 60.));
    let other = frozen.debug_bounds("pin-1").unwrap();
    for left_after in [1, 0] {
        let held = frozen.debug_bounds("pin-0").unwrap().center();
        frozen.simulate_mouse_down(held, left, none);
        frozen.simulate_mouse_down(held, right, none);
        frozen.simulate_mouse_up(held, right, none);
        let away = held + gpui::point(gpui::px(30.), gpui::px(30.));
        frozen.simulate_mouse_move(away, left, none);
        frozen.simulate_mouse_up(away, left, none);
        if left_after == 1 {
            assert_eq!(frozen.debug_bounds("pin-0"), Some(other));
        }
        assert!(frozen.debug_bounds("pin-1").is_none());
    }
    assert!(frozen.debug_bounds("pin-0").is_none());
    frozen.simulate_keystrokes("escape");
    gone(cx);

    // The system gave the layer another size than the screen's: what is cut
    // is what the user saw under the mark.
    let before = dropped();
    cx.simulate_keystrokes("ctrl-shift-f12");
    let mut frozen = layer(cx);
    frozen.simulate_resize(gpui::size(gpui::px(800.), gpui::px(400.)));
    drag(&mut frozen, (600., 200.), (700., 300.));
    to_project(&mut frozen);
    file_report(cx, &mut frozen, &shell, "On a stretched layer");
    gone(cx);
    assert_eq!(sent_since(&before), [((1200, 600), (200, 300))]);
}

/// Focuses `name` on the Sessions page as a reveal does, once its node lists
/// it with its folder known and `private` as expected: with private
/// workspaces named, the node lists a session as private until it has read
/// the folder it was started in, then lists it again.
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
    let as_expected = format!("{name} listed with its folder and private: {private}");
    until(cx, &as_expected, |cx| {
        listed(cx).is_some_and(|s| s.cwd.is_some() && s.private == Some(private))
    });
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
    let bounds = gpui::Bounds {
        origin: gpui::point(gpui::px(0.), gpui::px(0.)),
        size: gpui::size(gpui::px(800.), gpui::px(600.)),
    };
    Ok(ahjo_app_kit::capture::Screen {
        picture: ahjo_app_kit::capture::Picture {
            rgba: vec![40; 800 * 600 * 4],
            width: 800,
            height: 600,
        },
        bounds,
        display: None,
        windows: vec![ahjo_app_kit::pin_layer::Shown {
            bounds,
            title: "Korpi - Google Chrome".into(),
            program: "chrome.exe".into(),
            project: None,
        }],
    })
}

/// The same on a dense monitor: two of its pixels for each of the app's.
/// Every pixel holds its own place, which [`cut`] reads.
fn dense(cx: &App) -> Result<ahjo_app_kit::capture::Screen, Error> {
    Ok(ahjo_app_kit::capture::Screen {
        picture: Picture {
            rgba: (0..1200u32)
                .flat_map(|y| (0..1600u32).map(move |x| (x, y)))
                .flat_map(|(x, y)| [x as u8, y as u8, ((x >> 8) << 4 | y >> 8) as u8, 255])
                .collect(),
            width: 1600,
            height: 1200,
        },
        ..screen(cx)?
    })
}

/// Waits for the frozen window to go. The app's clock stands still, so
/// nothing it waits for by time, the raven's flight say, holds it.
fn gone(cx: &mut gpui::VisualTestContext) {
    until(cx, "the frozen window gone", |cx| cx.windows().len() == 1);
}
