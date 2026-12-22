//! Reporting from another page against an isolated Beads store.
#![cfg(unix)]
use ahjo_app_kit::{Host, Mounted, Page, mount};
use ahjo_node_kit::{Built, Listing, Setup};
use ahjo_testkit::app::until;
use ahjo_testkit::node::Node;
use gpui::{
    App, Context, FocusHandle, IntoElement, KeyDownEvent, Modifiers, Render, TestAppContext,
    Window, div, prelude::*,
};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{OnceLock, mpsc};
static GH: OnceLock<String> = OnceLock::new();
static BD: OnceLock<String> = OnceLock::new();
fn build_work(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_issue::build_with(
        setup,
        ahjo_issue::Bd::new(BD.get().unwrap()),
        ahjo_issue::Gh::new(GH.get().unwrap()),
    )
}
const WORK: Listing = Listing {
    build: &build_work,
    ..ahjo_issue::LISTING
};
use std::time::Duration;

/// A page that has the keyboard, counting the keys it gets.
struct Toy {
    focus: FocusHandle,
    keys: Rc<Cell<usize>>,
}
thread_local! {
    static TOY: RefCell<Option<(FocusHandle, Rc<Cell<usize>>)>> = const { RefCell::new(None) };
}
impl Page for Toy {
    const ID: &'static str = "toy";
    const TITLE: &'static str = "Toy";
    fn focus(&self, _: &App) -> Option<FocusHandle> {
        Some(self.focus.clone())
    }
}
impl Render for Toy {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let keys = self.keys.clone();
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(move |_: &KeyDownEvent, _, _| keys.set(keys.get() + 1))
            .child("Toy")
    }
}
fn toy(host: Host, window: &mut Window, cx: &mut App) -> Mounted {
    mount(host, window, cx, |_, _, cx| {
        let toy = Toy {
            focus: cx.focus_handle(),
            keys: Rc::new(Cell::new(0)),
        };
        TOY.with(|t| *t.borrow_mut() = Some((toy.focus.clone(), toy.keys.clone())));
        toy
    })
}

#[gpui::test]
fn reports_file_to_beads_and_github_with_context_and_escape_discards(cx: &mut TestAppContext) {
    let dir = ahjo_testkit::fresh_dir("ahjo-report-store");
    std::fs::create_dir(dir.join(".beads")).unwrap();
    std::fs::write(dir.join(".beads/prefix"), "reporttest").unwrap();
    let real_bd = dir.join("fake-bd");
    ahjo_testkit::tmux::write_script(
        &real_bd,
        include_str!("../../node/tests/fixtures/work/fake-bd.sh"),
    );
    // Beads answers only while the gate stands, so the test can hold the
    // projects back from the report.
    let gate = dir.join("gate");
    std::fs::write(&gate, "").unwrap();
    let bd = dir.join("gated-bd");
    ahjo_testkit::tmux::write_script(
        &bd,
        format!(
            "#!/bin/sh\nwhile [ ! -e '{}' ]; do sleep 0.02; done\nexec '{}' \"$@\"\n",
            gate.display(),
            real_bd.display()
        ),
    );
    BD.set(bd.display().to_string()).unwrap();
    let gh = dir.join("fake-gh");
    let args = dir.join("gh-args");
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../node/tests/fixtures/work/ahjo.json");
    let item = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../node/tests/fixtures/work/item.json");
    ahjo_testkit::tmux::write_script(
        &gh,
        format!(
            "#!/bin/sh\nif [ \"$1\" = issue ]; then printf '%s\\n' \"$@\" > '{0}'; cat >> '{0}'; echo https://github.com/o/r/issues/51; else case \"$*\" in *number=51*) cat '{1}';; *) cat '{2}';; esac; fi\n",
            args.display(),
            item.display(),
            fixture.display()
        ),
    );
    GH.set(gh.display().to_string()).unwrap();
    let (ready, wait) = mpsc::channel();
    let (stop, stopped) = mpsc::channel();
    let store = dir.clone();
    let thread = std::thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async move {
            let config = format!(
                "[issue]\nprojects = [{:?}]\nrepositories = [{:?}]\n",
                format!("beads {}", store.display()),
                "github o/r"
            );
            let node = Node::start(&[WORK], &config).await.unwrap();
            let list = vec!["list".to_owned(), "--node".into(), node.url()];
            let mut output = Vec::new();
            assert_eq!(
                ahjo_node_kit::cli::run("issue", &list, &mut output)
                    .await
                    .unwrap(),
                0
            );
            assert!(String::from_utf8(output).unwrap().contains("id=o/r#70"));
            let show = vec![
                "show".to_owned(),
                "--node".into(),
                node.url(),
                "--ref".into(),
                "gh:o/r#51".into(),
            ];
            let mut output = Vec::new();
            assert_eq!(
                ahjo_node_kit::cli::run("issue", &show, &mut output)
                    .await
                    .unwrap(),
                0
            );
            let output = String::from_utf8(output).unwrap();
            assert!(output.contains("gh:o/r#51") && output.contains("Example work item"));
            ready.send((node.url(), node.id())).unwrap();
            while stopped.try_recv().is_err() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            node.stop().await;
        });
    });
    let (url, node_id) = wait.recv().unwrap();
    let settings = ahjo_testkit::fresh_dir("ahjo-report-settings");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[toy, ahjo_issue_app::build],
            Some(url),
            Some(settings.join("app.json")),
            window,
            cx,
        )
    });
    until(cx, "link", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == ahjo_app_kit::link::client::LinkState::Open
        })
    });
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()));
    // The projects are held back while the report opens.
    std::fs::remove_file(&gate).unwrap();
    cx.simulate_keystrokes("ctrl-shift-f12");
    until(cx, "the report box", |cx| {
        cx.debug_bounds("report-goes").is_some()
    });
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy"));
    // Escape puts the project list away and leaves the report open.
    let point = cx.debug_bounds("report-goes").unwrap().center();
    cx.simulate_click(point, gpui::Modifiers::none());
    until(cx, "the project list", |cx| {
        cx.debug_bounds("report-pick").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "the list put away", |cx| {
        cx.debug_bounds("report-pick").is_none()
    });
    assert!(cx.debug_bounds("report-box").is_some(), "the report stays");
    // It goes nowhere until a project is picked, by typing its name. Enter
    // pressed before the projects come takes the project once it comes.
    let point = cx.debug_bounds("report-goes").unwrap().center();
    cx.simulate_click(point, gpui::Modifiers::none());
    until(cx, "the project list", |cx| {
        cx.debug_bounds("report-pick").is_some()
    });
    cx.simulate_input("ahjo-report-store");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("report-pick").is_some(),
        "Enter waits for the projects"
    );
    std::fs::write(&gate, "").unwrap();
    until(cx, "the list put away", |cx| {
        cx.debug_bounds("report-pick").is_none()
    });
    cx.simulate_input("Title");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("Body");
    cx.simulate_keystrokes("ctrl-enter");
    until(cx, "filed", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub()
                .read(cx)
                .frame
                .read(cx)
                .status
                .as_ref()
                .is_some_and(|s| s.text.starts_with("Filed reporttest-"))
        })
    });
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy"));
    let filed = dir.join(".beads/reporttest-1");
    assert_eq!(
        std::fs::read_to_string(filed.join("title")).unwrap(),
        "Title"
    );
    // gpui's test platform has no pixels to capture, and the node has no
    // terminals, so it shows no session: the report says so rather than
    // failing.
    let description = std::fs::read_to_string(filed.join("description")).unwrap();
    assert!(
        description.starts_with("Body\n\nReport: ")
            && description.contains("\n\nFiled from Ahjo Swarm's report.\nScreenshot: not taken: "),
        "{description}"
    );
    assert!(
        description.contains("\nSessions shown: none"),
        "{description}"
    );
    assert_eq!(std::fs::read_to_string(filed.join("type")).unwrap(), "task");
    cx.simulate_keystrokes("ctrl-shift-f12");
    until(cx, "the report box again", |cx| {
        cx.debug_bounds("report-goes").is_some()
    });
    choose(cx, "o/r");
    let chore = cx.debug_bounds("report-kind-chore").unwrap().center();
    cx.simulate_click(chore, Modifiers::none());
    cx.simulate_input("GitHub title");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("GitHub body");
    cx.simulate_keystrokes("ctrl-enter");
    until(cx, "GitHub filed", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub()
                .read(cx)
                .frame
                .read(cx)
                .status
                .as_ref()
                .is_some_and(|s| s.text == "Filed 51")
        })
    });
    let args = std::fs::read_to_string(&args).unwrap();
    assert!(
        args.starts_with(
            "issue\ncreate\n--repo\no/r\n--title\nGitHub title\n--body-file\n-\nGitHub body\n\nReport: "
        ),
        "{args}"
    );
    // A GitHub issue has no type to set, so its text says the one chosen.
    assert!(args.ends_with("\n\nType: chore"), "{args}");
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy"));
    // Another page asks for a report about a thing it shows, naming its
    // project and node: the report says what about, goes to that project
    // with no pick, and files the words with what the user wrote.
    let store = dir.file_name().unwrap().to_string_lossy().into_owned();
    let about = "Event on landmass (wsl): web failed".to_owned();
    cx.update(|_, cx| {
        host.ask(
            ahjo_app_kit::Ask::Report {
                about: about.clone(),
                project: Some(store.clone()),
                node: Some(ahjo_core::NodeId(node_id.clone())),
            },
            cx,
        )
    })
    .unwrap();
    until(cx, "the report about the event", |cx| {
        cx.debug_bounds("report-about").is_some()
    });
    let chosen: &'static str =
        Box::leak(format!("report-goes-to-{}", dir.display()).into_boxed_str());
    until(cx, "the page's project chosen", |cx| {
        cx.debug_bounds(chosen).is_some()
    });
    cx.simulate_input("It keeps failing");
    cx.simulate_keystrokes("ctrl-enter");
    until(cx, "filed from the page", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub()
                .read(cx)
                .frame
                .read(cx)
                .status
                .as_ref()
                .is_some_and(|s| s.text == "Filed reporttest-2")
        })
    });
    // Each report opens on a task, whatever the one before was.
    assert_eq!(
        std::fs::read_to_string(dir.join(".beads/reporttest-2/type")).unwrap(),
        "task"
    );
    let description = std::fs::read_to_string(dir.join(".beads/reporttest-2/description")).unwrap();
    assert!(
        description.contains(&format!("About: {about}")),
        "{description}"
    );
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy"));
    cx.simulate_keystrokes("ctrl-shift-f12");
    until(cx, "report reopened", |cx| {
        cx.debug_bounds("report-box").is_some()
    });
    cx.simulate_input("Discard me");
    cx.simulate_keystrokes("escape");
    until(cx, "report closed", |cx| {
        cx.debug_bounds("report-box").is_none()
    });
    // Its close control does as Escape: nothing is filed, the page it was
    // opened over stays, and the next key reaches that page.
    let (page, keys) = TOY.with(|t| t.borrow().clone()).expect("Toy was made");
    cx.update(|window, cx| window.focus(&page, cx));
    cx.simulate_keystrokes("ctrl-shift-f12");
    until(cx, "report reopened for its close", |cx| {
        cx.debug_bounds("report-box").is_some()
    });
    cx.simulate_input("Discard me too");
    let close = cx.debug_bounds("report-close").expect("its ×").center();
    cx.simulate_click(close, Modifiers::none());
    until(cx, "report closed by its ×", |cx| {
        cx.debug_bounds("report-box").is_none()
    });
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy"));
    let before = keys.get();
    cx.simulate_keystrokes("x");
    assert_eq!(keys.get(), before + 1, "the next key reaches the page");
    assert_eq!(
        std::fs::read_to_string(dir.join(".beads/count")).unwrap(),
        "2"
    );
    // One put away while it is being filed is filed, and says so without
    // touching the report opened since.
    cx.simulate_keystrokes("ctrl-shift-f12");
    until(cx, "a report to put away", |cx| {
        cx.debug_bounds("report-goes").is_some()
    });
    choose(cx, "ahjo-report-store");
    cx.simulate_input("Filed in the background");
    std::fs::remove_file(&gate).unwrap();
    cx.simulate_keystrokes("ctrl-enter");
    cx.simulate_keystrokes("escape");
    until(cx, "it is put away", |cx| {
        cx.debug_bounds("report-box").is_none()
    });
    cx.simulate_keystrokes("ctrl-shift-f12");
    until(cx, "the next report", |cx| {
        cx.debug_bounds("report-goes").is_some()
    });
    cx.simulate_input("Words of the next");
    std::fs::write(&gate, "").unwrap();
    until(cx, "the first filed", |cx| {
        shell.read_with(cx, |s, cx| {
            let frame = s.hub().read(cx).frame.read(cx);
            (frame.status.as_ref()).is_some_and(|s| s.text == "Filed reporttest-3")
        })
    });
    assert!(cx.debug_bounds("report-box").is_some(), "the next stays");
    choose(cx, "ahjo-report-store");
    cx.simulate_keystrokes("ctrl-enter");
    until(cx, "the next filed", |cx| {
        shell.read_with(cx, |s, cx| {
            let frame = s.hub().read(cx).frame.read(cx);
            (frame.status.as_ref()).is_some_and(|s| s.text == "Filed reporttest-4")
        })
    });
    let title = |n: u32| std::fs::read_to_string(dir.join(format!(".beads/reporttest-{n}/title")));
    assert_eq!(title(3).unwrap(), "Filed in the background");
    assert_eq!(title(4).unwrap(), "Words of the next");
    // No Sessions page runs here to say what the window draws, so a picture
    // of the window is left out.
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |hub, _| {
            hub.capture = |_| {
                Ok(ahjo_app_kit::capture::Picture {
                    rgba: vec![40; 64 * 48 * 4],
                    width: 64,
                    height: 48,
                })
            }
        })
    });
    cx.simulate_keystrokes("ctrl-shift-f12");
    until(cx, "the frozen window", |cx| cx.windows().len() == 2);
    let own = cx.update(|window, _| window.window_handle());
    let frozen = cx.windows().into_iter().find(|w| *w != own).unwrap();
    let mut frozen = gpui::VisualTestContext::from_window(frozen, cx);
    until(&mut frozen, "the pin layer", |cx| {
        cx.debug_bounds("pin-layer").is_some()
    });
    frozen.simulate_click(
        gpui::point(gpui::px(120.), gpui::px(200.)),
        Modifiers::none(),
    );
    until(&mut frozen, "the box says no picture goes", |cx| {
        cx.debug_bounds("report-no-picture").is_some()
    });
    stop.send(()).unwrap();
    thread.join().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

/// Picks the project `typed` names as the user does: the list, a few
/// letters, Enter. The keyboard is then back in the report's text.
fn choose(cx: &mut gpui::VisualTestContext, typed: &str) {
    let point = cx.debug_bounds("report-goes").unwrap().center();
    cx.simulate_click(point, gpui::Modifiers::none());
    until(cx, "the project list", |cx| {
        cx.debug_bounds("report-pick").is_some()
    });
    cx.simulate_input(typed);
    cx.simulate_keystrokes("enter");
    until(cx, "the list put away", |cx| {
        cx.debug_bounds("report-pick").is_none()
    });
}
