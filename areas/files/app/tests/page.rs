//! The Files page draws a node's real listing.
use ahjo_testkit::app::{Gesture, Served, Started, click, held_still, in_one_turn, serve, until};
use ahjo_testkit::node::Node;
use gpui::{Modifiers, ParentElement, TestAppContext, VisualTestContext};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::time::Duration;

thread_local! {
    static SENT: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
    static SEARCH_PAGE: std::cell::RefCell<Option<gpui::Entity<ahjo_files_app::FilesPage>>> = const { std::cell::RefCell::new(None) };
    static TERMINAL_PAGE: std::cell::RefCell<Option<gpui::Entity<ahjo_terminals_app::Terminals>>> = const { std::cell::RefCell::new(None) };
}

/// Files as `ahjo_files_app::build` mounts it, the page kept for the test.
fn observed_files_panel(
    host: ahjo_app_kit::Host,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> ahjo_app_kit::Mounted {
    ahjo_app_kit::mount(host, window, cx, |host, window, cx| {
        let mut page = ahjo_files_app::FilesPage::new(host.clone(), window, cx);
        SEARCH_PAGE.with(|page| *page.borrow_mut() = Some(cx.entity()));
        let owner = cx.weak_entity();
        let panel = gpui::AppContext::new(cx, |cx| {
            ahjo_files_app::FilesPage::panel(owner, host, window, cx)
        });
        page.panel = Some(panel);
        page
    })
}

fn observed_terminals(
    host: ahjo_app_kit::Host,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> ahjo_app_kit::Mounted {
    ahjo_app_kit::mount(host, window, cx, |host, window, cx| {
        TERMINAL_PAGE.with(|page| *page.borrow_mut() = Some(cx.entity()));
        ahjo_terminals_app::Terminals::new(host, window, cx)
    })
}

fn observed_files(
    host: ahjo_app_kit::Host,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> ahjo_app_kit::Mounted {
    ahjo_app_kit::mount(host, window, cx, |host, window, cx| {
        SEARCH_PAGE.with(|page| *page.borrow_mut() = Some(cx.entity()));
        ahjo_files_app::FilesPage::new(host, window, cx)
    })
}

struct Toy;
impl ahjo_app_kit::Page for Toy {
    const ID: &'static str = "toy";
    const TITLE: &'static str = "Toy";
    const ANSWERS: &'static [ahjo_app_kit::Answers] = &[ahjo_app_kit::Answers::Send];
    fn answer(
        &mut self,
        ask: ahjo_app_kit::Ask,
        _: &'static str,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) {
        if let ahjo_app_kit::Ask::Send { reference, .. } = ask {
            SENT.with(|sent| *sent.borrow_mut() = Some(reference));
        }
    }
}
impl gpui::Render for Toy {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div().child("Toy page")
    }
}
fn toy(
    host: ahjo_app_kit::Host,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> ahjo_app_kit::Mounted {
    ahjo_app_kit::mount(host, window, cx, |_, _, _| Toy)
}

fn start(root: std::path::PathBuf) -> Served<()> {
    start_with_terminal(root, None, None)
}
/// A node serving files under `root`, and the sessions on `socket`, with
/// `home` as its home if given.
fn start_with_terminal(
    root: std::path::PathBuf,
    socket: Option<std::path::PathBuf>,
    home: Option<std::path::PathBuf>,
) -> Served<()> {
    serve(move || async move {
        let mut config = format!(
            "[files]\nroots = [{}]\n",
            serde_json::to_string(root.to_str().unwrap()).unwrap()
        );
        let areas = if let Some(socket) = socket {
            config.push_str(&format!("[terminals]\nsocket = {:?}\n", socket));
            vec![ahjo_files::LISTING, ahjo_terminals::LISTING]
        } else {
            vec![ahjo_files::LISTING]
        };
        let node = match home {
            Some(home) => Node::start_at_home(home, &areas, &config).await,
            None => Node::start(&areas, &config).await,
        };
        Started::new(node.unwrap(), ())
    })
}

/// After the edge panel is opened or put away: it slides over real time and
/// draws its last frame on a timer, so wait out the slide, run the timer and
/// draw again.
fn slid(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    std::thread::sleep(Duration::from_millis(
        ahjo_app_kit::theme::motion::PANEL_SLIDE + 40,
    ));
    cx.executor().advance_clock(Duration::from_millis(500));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}
fn leak(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}
/// The menu on a row, from a right click.
fn menu_on(cx: &mut VisualTestContext, row: &'static str) {
    let at = cx.debug_bounds(row).expect("row").center();
    cx.simulate_mouse_down(at, gpui::MouseButton::Right, Modifiers::none());
    until(cx, "row menu", |cx| {
        cx.debug_bounds("menu-label-Copy path").is_some()
    });
}
/// Clicks a row of the open menu by its words.
fn menu(cx: &mut VisualTestContext, label: &str) {
    click(cx, leak(format!("menu-label-{label}")));
}
fn drop_files(cx: &mut VisualTestContext, row: &'static str, files: Vec<std::path::PathBuf>) {
    let position = cx.debug_bounds(row).expect("drop target").center();
    cx.simulate_event(gpui::FileDropEvent::Entered {
        position,
        paths: gpui::ExternalPaths(files.into_iter().collect()),
    });
    cx.simulate_event(gpui::FileDropEvent::Submit { position });
}
/// What the window's status says now.
fn status(shell: &gpui::Entity<ahjo_app_shell::Shell>, cx: &mut VisualTestContext) -> String {
    shell.read_with(cx, |s, cx| {
        s.hub()
            .read(cx)
            .frame
            .read(cx)
            .status
            .as_ref()
            .map(|s| s.text.clone())
            .unwrap_or_default()
    })
}
/// When that was said: the same words said again are news.
fn said_at(
    shell: &gpui::Entity<ahjo_app_shell::Shell>,
    cx: &mut VisualTestContext,
) -> Option<std::time::SystemTime> {
    shell.read_with(cx, |s, cx| {
        let frame = s.hub().read(cx).frame.clone();
        frame.read(cx).status.as_ref().map(|s| s.at)
    })
}
/// The page's tree, read: its first root open.
fn tree(cx: &mut VisualTestContext, row: &'static str) {
    until(cx, "the tree", |cx| cx.debug_bounds(row).is_some());
}
/// Lets the page's watch look once.
fn watch_once(cx: &mut VisualTestContext) {
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
}
fn kept(
    shell: &gpui::Entity<ahjo_app_shell::Shell>,
    cx: &mut VisualTestContext,
) -> ahjo_files_app::store::Kept {
    shell.read_with(cx, |s, cx| {
        s.hub()
            .read(cx)
            .settings
            .section::<ahjo_files_app::store::Kept>("files")
            .unwrap_or_default()
    })
}
fn modified(path: &std::path::Path, seconds_ago: u64) {
    let file = std::fs::File::options().write(true).open(path).unwrap();
    file.set_modified(std::time::SystemTime::now() - Duration::from_secs(seconds_ago))
        .unwrap();
}

/// Ctrl+Shift+O opens the Files panel on the page shown, its find to hand: the
/// one Files panel, which a printed path opens too, and which browses,
/// sends and remembers.
#[gpui::test]
fn the_files_panel_browses_sends_and_remembers_on_any_page(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-dock");
    std::fs::create_dir(root.join("folder")).unwrap();
    let file = root.join("folder/note.txt");
    std::fs::write(&file, "hello").unwrap();
    std::fs::write(root.join("folder/next.txt"), "next").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let settings = root.join("settings.json");
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(
            &[toy, terminal, ahjo_files_app::build],
            Some(url),
            Some(settings),
            w,
            cx,
        )
    });
    until(cx, "node connected", |cx| {
        shell.read_with(cx, |s, cx| {
            !ahjo_app_kit::Host::new(s.hub()).nodes(cx).is_empty()
        })
    });
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy"));
    assert!(shell.update(cx, |s, cx| {
        ahjo_app_kit::chords::rows(&s.chords(cx))
            .iter()
            .any(|row| row.label == "Find a file and open it")
    }));
    // Wide enough that the file's head holds Send.
    shell.update(cx, |s, cx| {
        s.hub()
            .update(cx, |h, cx| h.set_panel_width(480., false, cx))
    });
    assert!(cx.debug_bounds("panel-right").is_none(), "nothing open yet");
    cx.simulate_keystrokes("ctrl-shift-o");
    slid(cx);
    tree(cx, "file-row-folder");
    assert_eq!(
        shell.read_with(cx, |s, _| s.shown_page()),
        Some("toy"),
        "the panel opens beside the page shown"
    );
    assert!(
        cx.debug_bounds("panel-right").is_some(),
        "at the window's edge"
    );
    click(cx, "file-row-folder");
    tree(cx, "file-row-note.txt");
    click(cx, "file-row-note.txt");
    until(cx, "the panel's viewer, its file read", |cx| {
        cx.debug_bounds("files-edit").is_some()
    });
    SENT.with(|sent| *sent.borrow_mut() = None);
    click(cx, "files-send");
    until(cx, "sent reference", |_| {
        SENT.with(|sent| sent.borrow().is_some())
    });
    assert_eq!(
        SENT.with(|sent| sent.borrow().clone()),
        Some(format!("path {}", file.display()))
    );
    let panel_open =
        |cx: &mut VisualTestContext| shell.read_with(cx, |s, cx| s.hub().read(cx).panel_is_open());
    let note_tab = leak(format!(
        "panel-tab-files/file/{}/{}",
        running.id,
        file.display()
    ));
    // From a file its key brings the list, and from there puts it away.
    cx.simulate_keystrokes("ctrl-shift-i");
    tree(cx, "file-row-note.txt");
    assert!(cx.debug_bounds(note_tab).is_some(), "each in a tab");
    cx.simulate_keystrokes("ctrl-shift-i");
    slid(cx);
    until(cx, "closed", |cx| cx.debug_bounds("panel-right").is_none());
    assert!(!panel_open(cx));
    // The keyboard was in the panel: it comes back to the page, so the
    // panel's key still brings it back, the file still in its tab.
    cx.simulate_keystrokes("ctrl-shift-i");
    slid(cx);
    until(cx, "the list, the file picked", |cx| {
        cx.debug_bounds("picked-note.txt").is_some() && cx.debug_bounds("files-send").is_none()
    });
    assert!(panel_open(cx));
    click(cx, note_tab);
    until(cx, "the file as it was", |cx| {
        cx.debug_bounds("file-view-note.txt").is_some() && cx.debug_bounds("files-send").is_some()
    });
    cx.simulate_keystrokes("ctrl-shift-i");
    tree(cx, "file-row-note.txt");
    // Ctrl+Shift+O over a file opened brings the find over the list; again, with
    // the find in hand, it puts the panel away.
    click(cx, "file-row-note.txt");
    tree(cx, "file-view-note.txt");
    cx.simulate_keystrokes("ctrl-shift-o");
    until(cx, "the find over the list", |cx| {
        cx.debug_bounds("files-search").is_some() && cx.debug_bounds("file-view-note.txt").is_none()
    });
    cx.simulate_keystrokes("ctrl-shift-o");
    slid(cx);
    until(cx, "put away", |cx| {
        cx.debug_bounds("panel-right").is_none()
    });
    cx.simulate_keystrokes("ctrl-shift-i");
    slid(cx);
    tree(cx, "panel-to-files");
    click(cx, "file-row-note.txt");
    tree(cx, "file-view-note.txt");
    // Ctrl+W closes the file's tab, and the list shows again.
    cx.simulate_keystrokes("ctrl-w");
    until(cx, "its tab closed", |cx| {
        cx.debug_bounds(note_tab).is_none() && cx.debug_bounds("file-row-note.txt").is_some()
    });
    click(cx, "file-row-note.txt");
    tree(cx, "file-view-note.txt");
    // An edit stays in the panel until it is done: only saved contents cross.
    click(cx, "files-edit");
    until(cx, "editing, no hop", |cx| {
        cx.debug_bounds("files-save").is_some() && cx.debug_bounds("panel-to-files").is_none()
    });
    click(cx, "files-discard");
    tree(cx, "panel-to-files");
    click(cx, "panel-to-files");
    slid(cx);
    until(cx, "same file beside its siblings in Files", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("files")
            && cx.debug_bounds("file-view-note.txt").is_some()
            && cx.debug_bounds("file-row-next.txt").is_some()
    });
    // On Files' own page its panel's key opens no panel.
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |h, cx| h.set_panel_open(false, cx));
    });
    cx.simulate_keystrokes("ctrl-shift-i");
    assert!(!panel_open(cx));
    click(cx, "file-row-next.txt");
    tree(cx, "file-view-next.txt");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// The Files panel opens beside the terminals at the focused session's
/// folder; a find there reaches names and text. A path the session prints
/// opens in that same panel, the one Files beside the terminals, and the
/// terminal windows make room for it: the session's tmux window narrows.
#[cfg(unix)]
#[gpui::test]
fn a_printed_path_opens_the_one_files_panel_and_the_windows_make_room(cx: &mut TestAppContext) {
    let Some(tmux) = ahjo_testkit::tmux::Server::start_in("files-finish-terminal") else {
        assert!(std::env::var_os("AHJO_REQUIRE_TMUX").is_none());
        return;
    };
    let root = ahjo_testkit::fresh_dir("files-finish-terminal-root");
    std::fs::create_dir(root.join("sub")).unwrap();
    std::fs::create_dir(root.join("other")).unwrap();
    let file = root.join("sub/note.txt");
    std::fs::write(
        &file,
        format!(
            "{}find marker\n{}",
            "line\n".repeat(11),
            "tail\n".repeat(80)
        ),
    )
    .unwrap();
    let sub = root.join("sub").to_string_lossy().into_owned();
    tmux.run(&[
        "new-session",
        "-d",
        "-s",
        "alpha",
        "-x",
        "100",
        "-y",
        "30",
        "-c",
        &sub,
        "env PS1='$ ' sh",
    ]);
    let running = start_with_terminal(root.clone(), Some(tmux.socket_path()), None);
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(
            &[observed_terminals, ahjo_files_app::build],
            Some(url),
            None,
            w,
            cx,
        )
    });
    let row = leak(format!("row-{}::alpha", running.id));
    until(cx, "terminal session", |cx| cx.debug_bounds(row).is_some());
    ahjo_testkit::app::right_click(cx, row);
    ahjo_testkit::app::until(cx, "the session's menu", |cx| {
        cx.debug_bounds("menu-label-Attach to window").is_some()
    });
    ahjo_testkit::app::click(cx, "menu-label-Attach to window");
    let terminal = TERMINAL_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    until(cx, "terminal painted", |cx| {
        terminal.read_with(cx, |p, _| p.geo.borrow()[0].origin.is_some())
    });
    // Opened for its find: at the session's folder, picked.
    assert!(cx.debug_bounds("panel-right").is_none(), "nothing open yet");
    cx.simulate_keystrokes("ctrl-shift-o");
    slid(cx);
    until(cx, "the panel at the session's folder", |cx| {
        cx.debug_bounds("file-row-note.txt").is_some() && cx.debug_bounds("picked-sub").is_some()
    });
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("sessions"));
    assert!(
        cx.debug_bounds("file-row-other").is_some(),
        "the root shows"
    );
    click(cx, "files-search");
    cx.simulate_input("note");
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "name hit", |cx| {
        cx.debug_bounds("hit-note.txt").is_some()
    });
    click(cx, "files-search");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("find marker");
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "a find in the text offered", |cx| {
        cx.debug_bounds("files-in-text").is_some()
    });
    click(cx, "files-in-text");
    until(cx, "content hit", |cx| {
        cx.debug_bounds("hit-note.txt:12").is_some()
    });
    click(cx, "hit-note.txt:12");
    until(cx, "the panel's file", |cx| {
        cx.debug_bounds("file-view-note.txt").is_some()
            && cx.debug_bounds("files-code-top-9").is_some()
    });
    cx.simulate_keystrokes("ctrl-shift-i");
    until(cx, "the list again", |cx| {
        cx.debug_bounds("file-view-note.txt").is_none()
    });
    cx.simulate_keystrokes("ctrl-shift-i");
    slid(cx);
    until(cx, "the panel closed", |cx| {
        cx.debug_bounds("panel-right").is_none()
    });
    let width = || {
        tmux.display("alpha", "#{window_width}")
            .trim()
            .parse::<u32>()
            .unwrap()
    };
    // The windows widen again once the panel is gone: the width to compare
    // with is the one tmux holds after that claim lands, not the narrow one
    // it may still hold while the widening settles.
    until(cx, "the session's window widened", |cx| {
        cx.executor().advance_clock(Duration::from_millis(200));
        let claimed = terminal.read_with(cx, |p, _| {
            let at = p.slot_pane(0)?;
            let claim = p.fleet.claimed(&at.node, at.pane)?;
            p.resizing.is_empty().then_some(u32::from(claim.cols))
        });
        claimed.is_some_and(|cols| width() == cols)
    });
    let wide = width();
    let path = file.to_string_lossy().into_owned();
    tmux.run(&[
        "send-keys",
        "-t",
        "alpha",
        &format!("printf '%s\\n' '{}'", path),
        "Enter",
    ]);
    until(cx, "printed path", |cx| {
        terminal.read_with(cx, |p, _| {
            p.window_text(0)
                .is_some_and(|text| text.lines().any(|line| line.trim() == path))
        })
    });
    let position = terminal.read_with(cx, |p, _| {
        let text = p.window_text(0).unwrap();
        let (row, line) = text
            .lines()
            .enumerate()
            .find(|(_, line)| line.trim() == path)
            .unwrap();
        let col = line.find(&path).unwrap();
        let geo = p.geo.borrow()[0];
        let origin = geo.origin.unwrap();
        let cell = geo.cell.unwrap();
        gpui::point(
            origin.x + cell.width * (col as f32 + 1.5),
            origin.y + cell.height * (row as f32 + 0.5),
        )
    });
    cx.simulate_click(position, Modifiers::none());
    slid(cx);
    until(cx, "the path in the Files panel, slid in", |cx| {
        cx.debug_bounds("panel-right")
            .is_some_and(|panel| panel.size.width > gpui::px(0.))
            && cx.debug_bounds("file-view-note.txt").is_some()
    });
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("sessions"));
    assert!(
        cx.debug_bounds("terminals-beside").is_none(),
        "no second Files over the windows"
    );
    let panel = cx.debug_bounds("panel-right").unwrap();
    let viewer = cx.debug_bounds("files-viewer").unwrap();
    assert!(panel.contains(&viewer.center()), "{viewer:?} in {panel:?}");
    // The windows narrow beside the panel, and the shared session with
    // them once the resize settles.
    until(cx, "the window beside the panel", |cx| {
        terminal.read_with(cx, |p, _| {
            p.geo.borrow()[0]
                .body
                .is_some_and(|body| body.right() <= panel.left())
        })
    });
    until(cx, "the session's window narrowed", |cx| {
        cx.executor().advance_clock(Duration::from_millis(200));
        width() < wide
    });
    // A path as agents print it, relative to the pane's folder and with
    // its line and column, opens at that line.
    let printed = "edited note.txt:30:7";
    tmux.run(&[
        "send-keys",
        "-t",
        "alpha",
        &format!("printf '%s\\n' '{printed}'"),
        "Enter",
    ]);
    let position = |cx: &mut VisualTestContext| {
        terminal.read_with(cx, |p, _| {
            let text = p.window_text(0)?;
            let (row, line) = text
                .lines()
                .enumerate()
                .find(|(_, line)| line.trim() == printed)?;
            let col = line.find("note.txt")?;
            let geo = p.geo.borrow()[0];
            let (origin, cell) = (geo.origin?, geo.cell?);
            Some(gpui::point(
                origin.x + cell.width * (col as f32 + 1.5),
                origin.y + cell.height * (row as f32 + 0.5),
            ))
        })
    };
    until(cx, "the relative path printed", |cx| position(cx).is_some());
    let at = position(cx).unwrap();
    cx.simulate_click(at, Modifiers::none());
    until(cx, "line 30 in view, three lines above it", |cx| {
        cx.debug_bounds("file-view-note.txt").is_some()
            && cx.debug_bounds("files-code-top-27").is_some()
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Paths as agents print them that name their file only with the device's
/// help (ahjo-uza), printed in a real shell and clicked as the user
/// does: each opens the whole file beside the terminal. The shell's home
/// is not where it works, so a `~` path is the node's home.
#[cfg(unix)]
#[gpui::test]
fn printed_paths_with_spaces_unicode_home_and_ellipsis_open_whole(cx: &mut TestAppContext) {
    let Some(tmux) = ahjo_testkit::tmux::Server::start_in("files-printed-paths") else {
        assert!(std::env::var_os("AHJO_REQUIRE_TMUX").is_none());
        return;
    };
    let root = ahjo_testkit::fresh_dir("files-printed-paths-root");
    let home = root.join("home");
    let cache = home.join(".cache/audit");
    std::fs::create_dir_all(&cache).unwrap();
    std::fs::write(cache.join("home.txt"), "HOME TARGET\n").unwrap();
    let out = root.join("out");
    for dir in ["deep/long-directory-aaaa", "two/a-x", "two/a-y"] {
        std::fs::create_dir_all(out.join(dir)).unwrap();
    }
    // Each file says which it is, so the one opened is told by its text.
    for file in [
        "space name.txt",
        "üñicode.txt",
        "deep/long-directory-aaaa/target.txt",
        "two/a-x/same.txt",
        "two/a-y/same.txt",
    ] {
        std::fs::write(out.join(file), format!("{file}\n")).unwrap();
    }
    let lines: String = (1..=30)
        .map(|n| format!("line {n:02} alpha beta\n"))
        .collect();
    std::fs::write(out.join("lines.txt"), &lines).unwrap();
    let out_text = out.to_string_lossy().into_owned();
    tmux.run(&[
        "new-session",
        "-d",
        "-s",
        "beta",
        "-x",
        "160",
        "-y",
        "40",
        "-c",
        &home.to_string_lossy(),
        "env PS1='$ ' LC_ALL=C.UTF-8 sh",
    ]);
    let running = start_with_terminal(root.clone(), Some(tmux.socket_path()), Some(home.clone()));
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(
            &[observed_terminals, observed_files_panel],
            Some(url),
            None,
            w,
            cx,
        )
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    let row = leak(format!("row-{}::beta", running.id));
    until(cx, "terminal session", |cx| cx.debug_bounds(row).is_some());
    ahjo_testkit::app::right_click(cx, row);
    ahjo_testkit::app::until(cx, "the session's menu", |cx| {
        cx.debug_bounds("menu-label-Attach to window").is_some()
    });
    ahjo_testkit::app::click(cx, "menu-label-Attach to window");
    let terminal = TERMINAL_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    until(cx, "terminal painted", |cx| {
        terminal.read_with(cx, |p, _| p.geo.borrow()[0].origin.is_some())
    });
    // Prints `printed` on a line of its own and clicks the first letter of
    // `word` in it.
    // One command line: a second one typed while `clear` runs is not
    // echoed, and its output would follow the prompt.
    let print_and_click = |cx: &mut VisualTestContext, printed: &str, word: &str| {
        tmux.run(&[
            "send-keys",
            "-t",
            "beta:0",
            &format!("clear; printf '%s\\n' '{printed}'"),
            "Enter",
        ]);
        let position = |cx: &mut VisualTestContext| {
            terminal.read_with(cx, |p, _| {
                let text = p.window_text(0)?;
                let (row, line) = text
                    .lines()
                    .enumerate()
                    .find(|(_, line)| line.trim_end() == printed)?;
                let col = line[..line.find(word)?].chars().count();
                let geo = p.geo.borrow()[0];
                let (origin, cell) = (geo.origin?, geo.cell?);
                Some(gpui::point(
                    origin.x + cell.width * (col as f32 + 0.5),
                    origin.y + cell.height * (row as f32 + 0.5),
                ))
            })
        };
        until(cx, leak(format!("printed {printed}")), |cx| {
            position(cx).is_some()
        });
        let at = position(cx).unwrap();
        cx.simulate_click(at, Modifiers::none());
    };
    // The panel shows the file at `path`, its own text read from it.
    let opened = |cx: &mut VisualTestContext, path: &std::path::Path| {
        let want = path.to_string_lossy().into_owned();
        let text = std::fs::read_to_string(path).unwrap();
        slid(cx);
        until(cx, leak(format!("{want} in the panel")), |cx| {
            page.read_with(cx, |p, cx| {
                p.panel_tabs().iter().any(|t| {
                    let t = t.read(cx);
                    t.opened.as_ref().is_some_and(|o| {
                        o.path == want && matches!(o.show, ahjo_files_app::open::Show::Text { .. })
                    }) && t.code.read(cx).text() == text
                })
            })
        });
    };

    // A `~` path where the shell's folder is its home, then after a `cd`
    // out of it, once Ahjo has seen the pane's new folder.
    let home_path = "~/.cache/audit/home.txt";
    print_and_click(cx, home_path, "~/");
    opened(cx, &cache.join("home.txt"));
    tmux.run(&[
        "send-keys",
        "-t",
        "beta",
        &format!("cd '{out_text}'"),
        "Enter",
    ]);
    until(cx, "the pane's folder outside home", |cx| {
        terminal.read_with(cx, |p, _| {
            p.slot_pane(0)
                .and_then(|at| p.fleet.session_of_pane(&at.node, at.pane))
                .and_then(|s| s.cwd.clone())
                .is_some_and(|cwd| cwd == out_text)
        })
    });
    // Bare, with a space: the first word alone names nothing there.
    print_and_click(cx, &format!("{out_text}/space name.txt"), "/space");
    opened(cx, &out.join("space name.txt"));
    // Unicode, clicked on its ASCII end.
    print_and_click(cx, &format!("{out_text}/üñicode.txt"), "icode");
    opened(cx, &out.join("üñicode.txt"));
    print_and_click(cx, home_path, "cache");
    opened(cx, &cache.join("home.txt"));
    // In quotes, clicked on the word after the space.
    print_and_click(cx, &format!("\"{out_text}/space name.txt\""), "name.txt");
    opened(cx, &out.join("space name.txt"));
    // A line and column reach a file whose tab is open already: open it,
    // open another, then click it at `20:9`, the word `alpha` on line 20.
    print_and_click(cx, "./lines.txt", "lines");
    opened(cx, &out.join("lines.txt"));
    print_and_click(cx, &format!("{out_text}/üñicode.txt"), "icode");
    opened(cx, &out.join("üñicode.txt"));
    print_and_click(cx, "./lines.txt:20:9", "lines");
    opened(cx, &out.join("lines.txt"));
    until(cx, "line 20 at column 9", |cx| {
        page.read_with(cx, |p, cx| {
            let tabs = p.panel_tabs();
            let mut shown = tabs.iter().map(|t| t.read(cx));
            let lines = shown.find(|t| t.opened.as_ref().is_some_and(|o| o.name == "lines.txt"));
            let Some(code) = lines.map(|t| t.code.read(cx)) else {
                return false;
            };
            let at = code.selection();
            code.selected_text() == "alpha" && code.text()[..at.start].matches('\n').count() == 19
        })
    });
    // Shortened by an agent, relative to the pane's folder: one file has
    // those ends.
    print_and_click(cx, "Read(deep/long-directory-…/target.txt)", "target");
    opened(cx, &out.join("deep/long-directory-aaaa/target.txt"));
    // Two have these: both are offered, and the one picked opens.
    print_and_click(cx, "Read(two/a-…/same.txt)", "same");
    let picked = leak(format!("menu-label-{out_text}/two/a-y/same.txt"));
    until(cx, "a choice of the two", |cx| {
        cx.debug_bounds(picked).is_some()
            && cx
                .debug_bounds(leak(format!("menu-label-{out_text}/two/a-x/same.txt")))
                .is_some()
    });
    click(cx, picked);
    opened(cx, &out.join("two/a-y/same.txt"));
    // None has these: it says so, and opens nothing.
    print_and_click(cx, "Read(two/b-…/same.txt)", "same");
    until(cx, "said there is none", |cx| {
        status(&shell, cx).contains("names no file")
    });
    // A head that names no folder is looked for in the clicked pane's
    // folder, not the session's: make another window, in a folder with a
    // file of the same ends, the session's active one.
    let decoy = root.join("decoy");
    std::fs::create_dir_all(decoy.join("long-directory-aaaa")).unwrap();
    std::fs::write(decoy.join("long-directory-aaaa/target.txt"), "DECOY\n").unwrap();
    let decoy_text = decoy.to_string_lossy().into_owned();
    tmux.run(&["new-window", "-t", "beta", "-c", &decoy_text]);
    until(cx, "the session's folder is the other window's", |cx| {
        terminal.read_with(cx, |p, _| {
            p.slot_pane(0)
                .and_then(|at| p.fleet.session_of_pane(&at.node, at.pane))
                .and_then(|s| s.cwd.clone())
                .is_some_and(|cwd| cwd == decoy_text)
        })
    });
    print_and_click(cx, "/…/long-directory-aaaa/target.txt", "target");
    opened(cx, &out.join("deep/long-directory-aaaa/target.txt"));
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// The whole job: find a file by name, edit it, save it, send it.
#[cfg(unix)]
#[gpui::test]
fn browse_find_edit_save_and_send_to_a_session(cx: &mut TestAppContext) {
    let Some(tmux) = ahjo_testkit::tmux::Server::start_in("files-journey") else {
        assert!(std::env::var_os("AHJO_REQUIRE_TMUX").is_none());
        return;
    };
    let root = ahjo_testkit::fresh_dir("files-journey-root");
    std::fs::create_dir(root.join("folder")).unwrap();
    let file = root.join("folder/needle.txt");
    std::fs::write(&file, "before").unwrap();
    let received = tmux.dir().join("received");
    tmux.new_session("alpha", 100, 30);
    tmux.run(&[
        "send-keys",
        "-t",
        "alpha",
        &format!("cat > '{}'", received.display()),
        "Enter",
    ]);
    let running = start_with_terminal(root.clone(), Some(tmux.socket_path()), None);
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_terminals_app::build, ahjo_files_app::build],
            Some(url),
            None,
            window,
            cx,
        )
    });
    let row = leak(format!("row-{}::alpha", running.id));
    until(cx, "session in rail", |cx| cx.debug_bounds(row).is_some());
    ahjo_testkit::app::right_click(cx, row);
    ahjo_testkit::app::until(cx, "the session's menu", |cx| {
        cx.debug_bounds("menu-label-Attach to window").is_some()
    });
    ahjo_testkit::app::click(cx, "menu-label-Attach to window");
    click(cx, "tab-files");
    tree(cx, "file-row-folder");
    // Part of its name and Enter open it.
    cx.simulate_keystrokes("/");
    cx.simulate_input("needle");
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "search result", |cx| {
        cx.debug_bounds("hit-needle.txt").is_some()
    });
    cx.simulate_keystrokes("enter");
    until(cx, "viewer", |cx| {
        cx.debug_bounds("file-view-needle.txt").is_some() && cx.debug_bounds("files-edit").is_some()
    });
    click(cx, "files-edit");
    until(cx, "editor", |cx| cx.debug_bounds("files-save").is_some());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("after");
    // Esc while the save is on its way does not ask about the edit: it is
    // being saved, and editing ends when the node has answered.
    cx.simulate_keystrokes("ctrl-s");
    cx.simulate_keystrokes("escape");
    until(cx, "reading again", |cx| {
        cx.debug_bounds("files-send").is_some()
    });
    assert_eq!(std::fs::read(&file).unwrap(), b"after");
    assert!(cx.debug_bounds("files-unsaved").is_none());
    click(cx, "files-send");
    until(cx, "Send in the panel", |cx| {
        cx.debug_bounds("send-go").is_some()
    });
    assert_eq!(
        shell.read_with(cx, |s, _| s.shown_page()),
        Some("files"),
        "Files stays shown, Send beside it"
    );
    click(cx, "send-go");
    let expected = format!("path {}", file.display());
    until(cx, "reference delivered to session", |_| {
        std::fs::read_to_string(&received).is_ok_and(|text| text.contains(&expected))
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Many files changed in one folder stand as one Recent line; a click
/// opens it to those files, newest first, and each opens in one more. A
/// find from a folder under a hidden one covers that folder, and Esc goes
/// back to where the list was.
#[gpui::test]
fn a_recent_folder_opens_to_its_files_and_a_find_covers_where_you_stand(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-recent-folder");
    std::fs::create_dir_all(root.join("batch")).unwrap();
    std::fs::create_dir_all(root.join(".cache/walk")).unwrap();
    for n in 0..5u64 {
        let name = format!("batch/render-{n}.txt");
        std::fs::write(root.join(&name), &name).unwrap();
        modified(&root.join(&name), 100 + n * 10);
    }
    std::fs::write(root.join(".cache/walk/pic.txt"), "picture").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    until(cx, "the folder's line", |cx| {
        cx.debug_bounds("recent-batch/").is_some()
    });
    assert!(cx.debug_bounds("recent-render-0.txt").is_none());
    click(cx, "recent-batch/");
    until(cx, "the files changed in it", |cx| {
        cx.debug_bounds("recent-render-4.txt").is_some()
    });
    let newest = cx.debug_bounds("recent-render-0.txt").unwrap();
    let oldest = cx.debug_bounds("recent-render-4.txt").unwrap();
    assert!(newest.top() < oldest.top());
    click(cx, "recent-render-0.txt");
    until(cx, "one of them open", |cx| {
        cx.debug_bounds("file-view-render-0.txt").is_some()
    });
    // A second click on the line closes it.
    click(cx, "recent-batch/");
    until(cx, "the line closed", |cx| {
        cx.debug_bounds("recent-render-4.txt").is_none()
    });
    // A double click opens it and leaves it open: its second click does
    // not shut what its first opened.
    let at = cx.debug_bounds("recent-batch/").unwrap().center();
    for count in [1, 2] {
        cx.simulate_event(gpui::MouseDownEvent {
            button: gpui::MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count: count,
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            button: gpui::MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count: count,
        });
    }
    until(cx, "the line open after a double click", |cx| {
        cx.debug_bounds("recent-render-4.txt").is_some()
    });
    click(cx, "recent-batch/");
    until(cx, "the line closed again", |cx| {
        cx.debug_bounds("recent-render-4.txt").is_none()
    });

    // Standing in a folder under a hidden one, a find covers it; from
    // elsewhere the hidden folder stays out.
    click(cx, "files-search");
    cx.simulate_input("pic");
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "nothing from elsewhere", |cx| {
        cx.debug_bounds("files-note-No file name has \u{201c}pic\u{201d}")
            .is_some()
    });
    cx.simulate_keystrokes("escape");
    let walk = root.join(".cache/walk");
    let host = shell.read_with(cx, |s, _| {
        ahjo_app_kit::Host::new(s.hub()).for_page("files", &[])
    });
    let reveal = ahjo_app_kit::Ask::Reveal {
        what: "path".into(),
        id: walk.to_string_lossy().into_owned(),
        node: None,
        part: None,
        beside: false,
    };
    cx.update(|_, cx| host.ask(reveal, cx).unwrap());
    until(cx, "the hidden folder shown", |cx| {
        cx.debug_bounds("picked-walk").is_some()
    });
    click(cx, "files-search");
    cx.simulate_input("pic");
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "the file beside you", |cx| {
        cx.debug_bounds("hit-pic.txt").is_some()
    });
    // Esc ends the find where it began: on the folder.
    cx.simulate_keystrokes("escape");
    until(cx, "back on the folder", |cx| {
        cx.debug_bounds("picked-walk").is_some() && cx.debug_bounds("hit-pic.txt").is_none()
    });
    // Enter pressed before the node has answered opens the first file
    // found, when it is found.
    click(cx, "files-search");
    cx.simulate_input("pic");
    cx.simulate_keystrokes("enter");
    assert!(cx.debug_bounds("file-view-pic.txt").is_none());
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "the file found opened by the early Enter", |cx| {
        cx.debug_bounds("file-view-pic.txt").is_some()
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// What changed most recently comes first, newest at the top, and opens
/// in one click; the files it names show where they are only when asked.
#[gpui::test]
fn recent_changes_come_first_and_open_in_one_click(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-recent");
    std::fs::create_dir_all(root.join("deep/down")).unwrap();
    std::fs::create_dir(root.join(".hidden")).unwrap();
    for (name, ago) in [
        ("old.txt", 3000),
        ("deep/down/report.md", 10),
        ("middle.txt", 100),
        (".hidden/secret.txt", 1),
    ] {
        std::fs::write(root.join(name), name).unwrap();
        modified(&root.join(name), ago);
    }
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    until(cx, "recent changes", |cx| {
        cx.debug_bounds("recent-report.md").is_some()
            && cx.debug_bounds("recent-middle.txt").is_some()
            && cx.debug_bounds("recent-old.txt").is_some()
    });
    let report = cx.debug_bounds("recent-report.md").unwrap();
    let middle = cx.debug_bounds("recent-middle.txt").unwrap();
    let old = cx.debug_bounds("recent-old.txt").unwrap();
    assert!(report.top() < middle.top() && middle.top() < old.top());
    assert!(
        cx.debug_bounds("recent-secret.txt").is_none(),
        "hidden folders stay out"
    );
    tree(cx, "file-row-deep");
    let folders = cx.debug_bounds("file-row-deep").unwrap();
    assert!(old.bottom() <= folders.top());
    // With nothing open the newest shows unasked, and is not kept as the
    // file to come back to.
    until(cx, "the newest file shown", |cx| {
        cx.debug_bounds("file-view-report.md").is_some()
    });
    assert_eq!(kept(&shell, cx).file, None);
    click(cx, "recent-report.md");
    until(cx, "opened from recent", |cx| {
        kept(&shell, cx).file.is_some()
    });
    assert!(
        cx.debug_bounds("file-row-report.md").is_none(),
        "opening from Recent leaves the tree as it was"
    );
    menu_on(cx, "recent-report.md");
    menu(cx, "Show in tree");
    until(cx, "shown in the tree", |cx| {
        cx.debug_bounds("picked-report.md").is_some()
    });
    assert_eq!(
        kept(&shell, cx).file.as_deref(),
        root.join("deep/down/report.md").to_str()
    );
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A breadcrumb step's menu acts, in the side panel and on the page:
/// Show in the list, a folder in it, and a file in it.
#[gpui::test]
fn a_breadcrumb_menu_shows_the_folder_and_opens_what_is_in_it(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-crumb-menu");
    std::fs::create_dir_all(root.join("iris/sub")).unwrap();
    std::fs::write(root.join("iris/a.txt"), "a").unwrap();
    std::fs::write(root.join("iris/b.txt"), "b").unwrap();
    std::fs::write(root.join("iris/sub/c.txt"), "c").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[toy, ahjo_files_app::build], Some(url), None, w, cx)
    });
    until(cx, "node connected", |cx| {
        shell.read_with(cx, |s, cx| {
            !ahjo_app_kit::Host::new(s.hub()).nodes(cx).is_empty()
        })
    });
    shell.update(cx, |s, cx| {
        s.hub()
            .update(cx, |h, cx| h.set_panel_width(640., false, cx))
    });
    cx.simulate_keystrokes("ctrl-shift-o");
    slid(cx);
    tree(cx, "file-row-iris");
    click(cx, "file-row-iris");
    tree(cx, "file-row-a.txt");
    click(cx, "file-row-a.txt");
    until(cx, "the panel's file and its breadcrumb", |cx| {
        cx.debug_bounds("file-view-a.txt").is_some() && cx.debug_bounds("crumb-iris").is_some()
    });
    // A right click on the path line copies: a step its folder, the rest of
    // the line the file.
    for (on, path) in [("crumb-iris", "iris"), ("file-view-a.txt", "iris/a.txt")] {
        let line = cx.debug_bounds(on).unwrap();
        let at = match on {
            "crumb-iris" => line.center(),
            _ => gpui::point(line.right() - gpui::px(4.), line.center().y),
        };
        cx.simulate_mouse_down(at, gpui::MouseButton::Right, gpui::Modifiers::none());
        cx.simulate_mouse_up(at, gpui::MouseButton::Right, gpui::Modifiers::none());
        until(cx, "the path's menu", |cx| {
            cx.debug_bounds("menu-label-Copy path").is_some()
        });
        menu(cx, "Copy path");
        until(cx, "the menu closed", |cx| {
            cx.debug_bounds("menu-label-Copy path").is_none()
        });
        let copied = cx.read_from_clipboard().and_then(|c| c.text());
        assert_eq!(copied, Some(root.join(path).display().to_string()));
    }
    click(cx, "crumb-iris");
    until(cx, "the crumb menu, listed", |cx| {
        cx.debug_bounds("menu-label-Show in the list").is_some()
            && cx.debug_bounds("menu-label-b.txt").is_some()
            && cx.debug_bounds("menu-label-sub/").is_some()
    });
    let crumb = cx.debug_bounds("crumb-iris").unwrap();
    let popup = cx.debug_bounds("popup").unwrap();
    assert!(
        (popup.top() - crumb.bottom()).abs() <= gpui::px(1.) && popup.left() < crumb.right(),
        "{popup:?} hangs from the crumb {crumb:?}"
    );
    menu(cx, "Show in the list");
    until(cx, "crumb menu closed", |cx| {
        cx.debug_bounds("menu-label-Show in the list").is_none()
    });
    until(cx, "the folder shown in the panel's list", |cx| {
        cx.debug_bounds("file-view-a.txt").is_none() && cx.debug_bounds("picked-iris").is_some()
    });
    click(cx, "file-row-a.txt");
    until(cx, "the file again", |cx| {
        cx.debug_bounds("crumb-iris").is_some()
    });
    click(cx, "crumb-iris");
    until(cx, "folder row", |cx| {
        cx.debug_bounds("menu-label-sub/").is_some()
    });
    menu(cx, "sub/");
    // With what is in it: that moves the row of a.txt, which is clicked next.
    until(cx, "the folder from the menu, open in the list", |cx| {
        cx.debug_bounds("file-view-a.txt").is_none()
            && cx.debug_bounds("picked-sub").is_some()
            && cx.debug_bounds("file-row-c.txt").is_some()
    });
    click(cx, "file-row-a.txt");
    until(cx, "back on the file", |cx| {
        cx.debug_bounds("crumb-iris").is_some()
    });
    click(cx, "crumb-iris");
    until(cx, "file row", |cx| {
        cx.debug_bounds("menu-label-b.txt").is_some()
    });
    menu(cx, "b.txt");
    until(cx, "the file from the menu", |cx| {
        cx.debug_bounds("file-view-b.txt").is_some()
    });

    cx.simulate_keystrokes("ctrl-shift-i");
    until(cx, "the list again", |cx| {
        cx.debug_bounds("file-view-b.txt").is_none()
    });
    cx.simulate_keystrokes("ctrl-shift-i");
    slid(cx);
    until(cx, "panel away", |cx| {
        cx.debug_bounds("panel-right").is_none()
    });
    click(cx, "tab-files");
    tree(cx, "file-row-iris");
    click(cx, "file-row-iris");
    tree(cx, "file-row-a.txt");
    click(cx, "file-row-a.txt");
    until(cx, "the page's file and its breadcrumb", |cx| {
        cx.debug_bounds("file-view-a.txt").is_some() && cx.debug_bounds("crumb-iris").is_some()
    });
    click(cx, "crumb-iris");
    until(cx, "the page's crumb menu", |cx| {
        cx.debug_bounds("menu-label-Show in the list").is_some()
            && cx.debug_bounds("menu-label-b.txt").is_some()
    });
    menu(cx, "Show in the list");
    until(cx, "the folder picked in the page's list", |cx| {
        cx.debug_bounds("picked-iris").is_some()
    });
    click(cx, "crumb-iris");
    until(cx, "folder row on the page", |cx| {
        cx.debug_bounds("menu-label-sub/").is_some()
    });
    menu(cx, "sub/");
    until(cx, "the folder opened in the page's list", |cx| {
        cx.debug_bounds("picked-sub").is_some() && cx.debug_bounds("file-row-c.txt").is_some()
    });
    click(cx, "crumb-iris");
    until(cx, "file row on the page", |cx| {
        cx.debug_bounds("menu-label-b.txt").is_some()
    });
    menu(cx, "b.txt");
    until(cx, "the page shows the file from the menu", |cx| {
        cx.debug_bounds("file-view-b.txt").is_some()
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// What the page shows follows the disk while it is seen: a folder gains
/// a file, an open file reads again in place, an edit is never replaced.
#[gpui::test]
fn changes_on_disk_show_without_asking_and_never_replace_an_edit(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-live");
    std::fs::write(root.join("note.txt"), "first").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    tree(cx, "file-row-note.txt");
    // The page looks only while its window is the one in use.
    cx.update(|window, _| window.activate_window());
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    click(cx, "file-row-note.txt");
    until(cx, "read", |cx| {
        page.read_with(cx, |p, cx| p.code.read(cx).text() == "first")
    });
    watch_once(cx);
    std::fs::write(root.join("arrived.txt"), "new").unwrap();
    std::fs::write(root.join("note.txt"), "second").unwrap();
    modified(&root.join("note.txt"), 0);
    until(cx, "the new file and the new text", |cx| {
        watch_once(cx);
        cx.debug_bounds("file-row-arrived.txt").is_some()
            && page.read_with(cx, |p, cx| p.code.read(cx).text() == "second")
    });
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("mine");
    std::fs::write(root.join("note.txt"), "third").unwrap();
    modified(&root.join("note.txt"), 0);
    until(cx, "told it changed under the edit", |cx| {
        watch_once(cx);
        cx.debug_bounds("files-changed-on-disk").is_some()
    });
    assert_eq!(
        page.read_with(cx, |p, cx| p.code.read(cx).text().to_owned()),
        "mine"
    );
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "the save asks", |cx| {
        cx.debug_bounds("conflict-copy").is_some()
    });
    assert_eq!(std::fs::read(root.join("note.txt")).unwrap(), b"third");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// The marks of changed lines are those of the text shown: a file that
/// changes on disk is marked where its changes are now.
#[gpui::test]
fn a_file_read_again_from_disk_is_marked_where_it_changed_now(cx: &mut TestAppContext) {
    let root = repository(
        "files-live-marks",
        &[("note.txt", "a\nb\nc\nd\n")],
        &[("note.txt", "a\nB\nc\nd\n")],
    );
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    tree(cx, "file-row-note.txt");
    cx.update(|window, _| window.activate_window());
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    let marked = |cx: &mut VisualTestContext| -> Vec<usize> {
        page.read_with(cx, |p, cx| {
            p.code.read(cx).marks().iter().map(|m| m.0).collect()
        })
    };
    click(cx, "file-row-note.txt");
    until(cx, "the change marked", |cx| marked(cx) == [1]);
    watch_once(cx);
    std::fs::write(root.join("note.txt"), "a\nb\nc\nD\n").unwrap();
    modified(&root.join("note.txt"), 0);
    until(cx, "the new text", |cx| {
        watch_once(cx);
        page.read_with(cx, |p, cx| p.code.read(cx).text() == "a\nb\nc\nD\n")
    });
    until(cx, "the change of now marked", |cx| {
        watch_once(cx);
        marked(cx) == [3]
    });
    // Nothing differs any more: nothing is marked.
    std::fs::write(root.join("note.txt"), "a\nb\nc\nd\n").unwrap();
    modified(&root.join("note.txt"), 0);
    until(cx, "no change marked", |cx| {
        watch_once(cx);
        marked(cx).is_empty()
            && page.read_with(cx, |p, _| p.opened.as_ref().unwrap().diff.is_none())
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Back from another window, what changed meanwhile shows at once: the
/// test's clock, which the watch's turns wait for, never moves.
#[gpui::test]
fn coming_back_to_the_window_shows_what_changed_at_once(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-window-back");
    std::fs::write(root.join("note.txt"), "first").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    tree(cx, "file-row-note.txt");
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    let reads = |cx: &mut VisualTestContext, words: &str| {
        page.read_with(cx, |p, cx| p.code.read(cx).text() == words)
    };
    click(cx, "file-row-note.txt");
    until(cx, "read", |cx| reads(cx, "first"));
    cx.deactivate_window();
    std::fs::write(root.join("note.txt"), "second").unwrap();
    modified(&root.join("note.txt"), 0);
    cx.update(|window, _| window.activate_window());
    until(cx, "the new text", |cx| reads(cx, "second"));
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A file deleted under an unsaved edit takes nothing with it: the text
/// stays in view, also after another tab, and Save offers to put it back.
#[gpui::test]
fn an_edit_outlives_its_file_and_saves_it_back(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-deleted-under");
    std::fs::write(root.join("note.txt"), "first").unwrap();
    std::fs::write(root.join("other.txt"), "other").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    tree(cx, "file-row-note.txt");
    cx.update(|window, _| window.activate_window());
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    let text =
        |cx: &mut VisualTestContext| page.read_with(cx, |p, cx| p.code.read(cx).text().to_owned());
    click(cx, "file-row-note.txt");
    until(cx, "read", |cx| text(cx) == "first");
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("mine");
    std::fs::remove_file(root.join("note.txt")).unwrap();
    let told = |cx: &mut VisualTestContext| cx.debug_bounds("files-deleted-on-disk").is_some();
    until(cx, "told it was deleted under the edit", |cx| {
        watch_once(cx);
        told(cx)
    });
    assert_eq!(text(cx), "mine");
    let open = |cx: &mut VisualTestContext, name: &str| {
        let path = root.join(name).to_string_lossy().into_owned();
        page.update_in(cx, |p, w, cx| p.open(p.here(path), w, cx));
    };
    open(cx, "other.txt");
    until(cx, "the other file", |cx| text(cx) == "other");
    open(cx, "note.txt");
    until(cx, "the edit back, still told", |cx| {
        text(cx) == "mine" && told(cx)
    });
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "asked", |cx| {
        cx.debug_bounds("conflict-restore").is_some()
    });
    // Made again by another before the press: theirs is never overwritten.
    // The refused save reads the file again, and the button goes once that
    // finds theirs: it is pressed in one turn, before the app takes the answer.
    held_still(cx, "conflict-restore");
    std::fs::write(root.join("note.txt"), "theirs").unwrap();
    in_one_turn(cx, &[Gesture::Click("conflict-restore")]);
    until(cx, "asked about theirs instead", |cx| {
        let is_saving = page.read_with(cx, |p, _| p.opened.as_ref().unwrap().saving.is_some());
        let (copy, restore) = ("conflict-copy", "conflict-restore");
        !is_saving && cx.debug_bounds(copy).is_some() && cx.debug_bounds(restore).is_none()
    });
    assert_eq!(std::fs::read(root.join("note.txt")).unwrap(), b"theirs");
    std::fs::remove_file(root.join("note.txt")).unwrap();
    cx.simulate_keystrokes("ctrl-s");
    click(cx, "conflict-restore");
    until(cx, "saved back", |_| {
        std::fs::read(root.join("note.txt")).is_ok_and(|b| b == b"mine")
    });
    until(cx, "nothing left to tell", |cx| !told(cx));
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Closing the window over an edit asks first; Keep editing, or Escape,
/// puts the keyboard back in the editor, so typing goes on (ahjo-azn).
#[gpui::test]
fn after_the_close_guard_typing_goes_on_in_the_editor(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-close-guard");
    std::fs::write(root.join("note.txt"), "first").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    tree(cx, "file-row-note.txt");
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    click(cx, "file-row-note.txt");
    until(cx, "read", |cx| {
        page.read_with(cx, |p, cx| p.code.read(cx).text() == "first")
    });
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("a");
    let text =
        |cx: &mut VisualTestContext| page.read_with(cx, |p, cx| p.code.read(cx).text().to_owned());
    assert_eq!(text(cx), "a");
    for (keep, typed, expected) in [("click", "b", "ab"), ("escape", "c", "abc")] {
        assert!(!cx.simulate_close(), "the edit holds the window");
        until(cx, "the close guard", |cx| {
            cx.debug_bounds("close-guard").is_some()
        });
        match keep {
            "click" => click(cx, "close-stay"),
            _ => cx.simulate_keystrokes("escape"),
        }
        until(cx, "the guard gone", |cx| {
            cx.debug_bounds("close-guard").is_none()
        });
        cx.simulate_input(typed);
        cx.run_until_parked();
        assert_eq!(text(cx), expected, "typed after {keep}");
    }
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A long log reads whole and opens at its end; it is too large to edit
/// here, and says so.
#[gpui::test]
fn a_long_log_opens_at_its_end(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-log");
    let log: String = (1..=60_000)
        .map(|n| format!("line {n} of the build\n"))
        .collect();
    assert!(log.len() > ahjo_files_app::open::MAX_EDIT);
    std::fs::write(root.join("build.log"), &log).unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    tree(cx, "file-row-build.log");
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    click(cx, "file-row-build.log");
    until(cx, "the end in view", |cx| {
        page.read_with(cx, |p, cx| {
            let code = p.code.read(cx);
            code.text().len() == log.len() && code.top_line() > 59_000 && code.at_end()
        })
    });
    assert!(cx.debug_bounds("files-edit").is_none());
    assert!(cx.debug_bounds("files-send").is_some());
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Text too long to show whole shows its first lines, or a log its last,
/// read only, and says how much of the file that is (ahjo-4zw.5).
#[gpui::test]
fn text_too_long_to_show_whole_shows_a_part_and_says_so(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-part");
    let lines: String = (1..=1_300_000)
        .map(|n| format!("{n:07} numbered\n"))
        .collect();
    assert!(lines.len() > ahjo_files_app::open::MAX_TEXT);
    std::fs::write(root.join("big.txt"), &lines).unwrap();
    std::fs::write(root.join("big.log"), &lines).unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    tree(cx, "file-row-big.txt");
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    let said = |cx: &mut gpui::VisualTestContext| {
        page.read_with(cx, |p, _| match p.opened.as_ref().map(|o| &o.show) {
            Some(ahjo_files_app::open::Show::Text {
                part: Some(part), ..
            }) => Some(part.says()),
            _ => None,
        })
    };
    click(cx, "file-row-big.txt");
    until(cx, "its first lines", |cx| {
        page.read_with(cx, |p, cx| {
            p.code.read(cx).text().starts_with("0000001 numbered\n")
        }) && cx.debug_bounds("files-part").is_some()
    });
    let first = said(cx).unwrap();
    assert!(
        first.starts_with("Its first ") && first.ends_with(" of 21 MB"),
        "{first}"
    );
    assert!(cx.debug_bounds("files-edit").is_none());
    click(cx, "file-row-big.log");
    until(cx, "a log's last lines", |cx| {
        page.read_with(cx, |p, cx| {
            p.code.read(cx).text().ends_with("1300000 numbered\n")
        }) && said(cx).is_some_and(|s| s.starts_with("Its last "))
    });
    assert!(cx.debug_bounds("files-edit").is_none());
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[gpui::test]
fn upload_drop_conflicts_picker_and_node_error(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let root = ahjo_testkit::fresh_dir("files-upload-root");
    let sources = ahjo_testkit::fresh_dir("files-upload-sources");
    std::fs::create_dir(root.join("target")).unwrap();
    std::fs::create_dir(root.join("locked")).unwrap();
    std::fs::set_permissions(root.join("locked"), std::fs::Permissions::from_mode(0o555)).unwrap();
    let first = sources.join("one.bin");
    let second = sources.join("two.txt");
    std::fs::write(&first, [0, 255, 128, 42]).unwrap();
    std::fs::write(&second, b"second file").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    until(cx, "folder rows", |cx| {
        cx.debug_bounds("file-row-target").is_some() && cx.debug_bounds("file-row-locked").is_some()
    });
    drop_files(cx, "file-row-target", vec![first.clone(), second.clone()]);
    until(cx, "two files uploaded", |_| {
        std::fs::read(root.join("target/one.bin")).ok().as_deref() == Some(&[0, 255, 128, 42])
            && std::fs::read(root.join("target/two.txt")).ok().as_deref() == Some(b"second file")
    });
    std::fs::write(&second, b"changed").unwrap();
    drop_files(cx, "file-row-target", vec![second.clone()]);
    until(cx, "collision options", |cx| {
        cx.debug_bounds("upload-replace").is_some() && cx.debug_bounds("upload-keep").is_some()
    });
    click(cx, "upload-keep");
    until(cx, "both files", |_| {
        std::fs::read(root.join("target/two (2).txt"))
            .ok()
            .as_deref()
            == Some(b"changed")
    });
    assert_eq!(
        std::fs::read(root.join("target/two.txt")).unwrap(),
        b"second file"
    );
    drop_files(cx, "file-row-target", vec![second.clone()]);
    until(cx, "replace option", |cx| {
        cx.debug_bounds("upload-replace").is_some()
    });
    click(cx, "upload-replace");
    until(cx, "replacement", |_| {
        std::fs::read(root.join("target/two.txt")).ok().as_deref() == Some(b"changed")
    });
    drop_files(cx, "file-row-locked", vec![first.clone()]);
    until(cx, "node permission error", |cx| {
        status(&shell, cx).contains("Permission denied")
    });
    menu_on(cx, "file-row-target");
    menu(cx, "Upload…");
    assert!(cx.did_prompt_for_paths());
    let third = sources.join("picked.txt");
    std::fs::write(&third, b"picked").unwrap();
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.files && options.multiple && !options.directories);
        Some(vec![third])
    });
    until(cx, "picker upload", |_| {
        std::fs::read(root.join("target/picked.txt"))
            .ok()
            .as_deref()
            == Some(b"picked")
    });
    drop(running);
    std::fs::set_permissions(root.join("locked"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::remove_dir_all(root).unwrap();
    std::fs::remove_dir_all(sources).unwrap();
}

/// The menu on a row copies its path and downloads it; the tree and the
/// file open are kept across a restart.
#[gpui::test]
fn file_menu_copies_and_downloads_and_the_tree_is_kept(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-menu-journey");
    let downloads = ahjo_testkit::fresh_dir("files-menu-downloads");
    std::fs::create_dir(root.join("folder")).unwrap();
    let bytes = b"\x00\xffdownload\n";
    std::fs::write(root.join("folder/note.bin"), bytes).unwrap();
    std::fs::write(root.join("folder/read.txt"), "read").unwrap();
    let running = start(root.clone());
    let settings = root.join("app.json");
    std::fs::write(
        &settings,
        serde_json::to_vec(&serde_json::json!({"files":{"download_folder":downloads}})).unwrap(),
    )
    .unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let saved = settings.clone();
    let test_cx = cx;
    let (shell, cx) = test_cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), Some(saved), w, cx)
    });
    tree(cx, "file-row-folder");
    click(cx, "file-row-folder");
    tree(cx, "file-row-note.bin");
    menu_on(cx, "file-row-note.bin");
    menu(cx, "Copy path");
    assert_eq!(
        cx.read_from_clipboard().and_then(|x| x.text()),
        Some(root.join("folder/note.bin").to_string_lossy().into_owned())
    );
    menu_on(cx, "file-row-note.bin");
    menu(cx, "Download");
    let destination = downloads.join("note.bin");
    let notice = format!("Downloaded to {}", destination.display());
    until(cx, "download and destination notice", |cx| {
        std::fs::read(&destination).ok().as_deref() == Some(bytes) && status(&shell, cx) == notice
    });
    click(cx, "file-row-read.txt");
    until(cx, "opened", |cx| {
        cx.debug_bounds("file-view-read.txt").is_some()
    });
    // The viewer's "..." hangs from itself, and its letters act on the file shown.
    let more = cx.debug_bounds("files-more").expect("the viewer's more");
    click(cx, "files-more");
    until(cx, "the file's menu", |cx| {
        cx.debug_bounds("menu-key-Copy path").is_some()
    });
    let popup = cx.debug_bounds("popup").expect("in a popup");
    assert!(
        (popup.top() - more.bottom()).abs() <= gpui::px(1.)
            && popup.left() < more.right()
            && popup.right() > more.left(),
        "{popup:?} hangs from {more:?}"
    );
    let outlined = cx
        .debug_bounds("popup-origin")
        .expect("what it opened from, outlined");
    assert!(
        outlined.contains(&more.center()) && outlined.size.width <= more.size.width + gpui::px(8.),
        "the \u{2026} is outlined: {outlined:?} on {more:?}"
    );
    cx.simulate_keystrokes("c");
    until(cx, "C copied the shown file's path", |cx| {
        cx.debug_bounds("popup").is_none()
            && cx.read_from_clipboard().and_then(|x| x.text())
                == Some(root.join("folder/read.txt").to_string_lossy().into_owned())
    });
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "tree saved", |_| {
        std::fs::read(&settings)
            .ok()
            .and_then(|v| serde_json::from_slice::<serde_json::Value>(&v).ok())
            .is_some_and(|v| v["files"]["file"].as_str() == root.join("folder/read.txt").to_str())
    });
    let url = running.url.clone();
    let saved = settings.clone();
    let (_, again) = test_cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), Some(saved), w, cx)
    });
    until(again, "the same tree and file after a restart", |cx| {
        cx.debug_bounds("file-view-read.txt").is_some()
            && cx.debug_bounds("file-row-note.bin").is_some()
            && cx.debug_bounds("picked-read.txt").is_some()
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
    std::fs::remove_dir_all(downloads).unwrap();
}

#[gpui::test]
fn page_renders_node_data(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-page");
    std::fs::write(root.join("note.txt"), "hello").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let settings = root.join("app.json");
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_files_app::build],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    until(cx, "Files page", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("files")
    });
    tree(cx, "file-row-note.txt");
    click(cx, "file-row-note.txt");
    until(cx, "file viewer", |cx| {
        cx.debug_bounds("files-edit").is_some()
    });
    let viewer = cx.debug_bounds("files-viewer").unwrap();
    let page = cx.debug_bounds("files-page").unwrap();
    assert!(
        viewer.size.width >= page.size.width / 2.,
        "viewer should use at least half the window"
    );
    let row = cx.debug_bounds("file-row-note.txt").unwrap();
    let new = cx.debug_bounds("files-new").expect("New drawn");
    assert!(
        new.right() <= viewer.left() && new.bottom() <= row.top(),
        "New stays in the list's head"
    );
    for id in ["files-send", "files-edit"] {
        let action = cx.debug_bounds(id).expect("action drawn");
        assert!(
            action.right() <= viewer.right() && action.bottom() <= row.top(),
            "{id} stays in the viewer's head"
        );
    }
    menu_on(cx, "file-row-note.txt");
    assert!(
        cx.debug_bounds("file-view-note.txt").is_some(),
        "right-click keeps the viewer"
    );
    menu(cx, "Copy path");
    let edit = cx.debug_bounds("files-edit").unwrap().center();
    cx.simulate_click(edit, Modifiers::none());
    until(cx, "editing", |cx| cx.debug_bounds("files-save").is_some());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("edited");
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "saved text", |_| {
        std::fs::read(root.join("note.txt")).ok().as_deref() == Some(b"edited")
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Revealing either kind of path opens its actual location, including a root
/// and a folder whose name looks like a media file.
#[gpui::test]
fn reveal_opens_files_and_lists_folders(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-reveal");
    let folder = root.join("clips.pdf");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("note.txt"), "hello reveal").unwrap();
    std::fs::write(root.join("outside.txt"), "outside").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[toy, ahjo_files_app::build], Some(url), None, window, cx)
    });
    until(cx, "node linked", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == ahjo_app_kit::link::client::LinkState::Open
        })
    });
    let host = shell.read_with(cx, |s, _| {
        ahjo_app_kit::Host::new(s.hub()).for_page("toy", &[])
    });
    let reveal = |path: &std::path::Path| ahjo_app_kit::Ask::Reveal {
        what: "path".into(),
        id: path.to_string_lossy().into_owned(),
        node: Some(ahjo_core::NodeId(running.id.clone())),
        part: None,
        beside: false,
    };
    cx.update(|_, cx| host.ask(reveal(&folder.join("note.txt")), cx).unwrap());
    until(cx, "revealed file picked and open", |cx| {
        cx.debug_bounds("picked-note.txt").is_some()
            && cx.debug_bounds("file-view-note.txt").is_some()
            && cx.debug_bounds("files-edit").is_some()
    });
    cx.update(|_, cx| host.ask(reveal(&root), cx).unwrap());
    until(cx, "revealed root picked", |cx| {
        cx.debug_bounds("file-row-outside.txt").is_some()
            && cx.debug_bounds("file-row-clips.pdf").is_some()
            && cx.debug_bounds("picked-note.txt").is_none()
    });
    cx.update(|_, cx| host.ask(reveal(&folder), cx).unwrap());
    until(cx, "revealed folder picked, its contents shown", |cx| {
        cx.debug_bounds("picked-clips.pdf").is_some()
            && cx.debug_bounds("file-row-note.txt").is_some()
    });
    assert!(cx.debug_bounds("file-view-clips.pdf").is_none());
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Carries the old editor's discard/keep interaction through the node.
#[gpui::test]
fn editing_by_keyboard_keeps_the_work_and_discard_restores_it(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-draft");
    std::fs::write(root.join("draft.txt"), "original").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, window, cx)
    });
    tree(cx, "file-row-draft.txt");
    click(cx, "file-row-draft.txt");
    until(cx, "viewer", |cx| cx.debug_bounds("files-edit").is_some());
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("unsaved");
    until(cx, "says it is unsaved", |cx| {
        cx.debug_bounds("files-unsaved").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "discard question", |cx| {
        cx.debug_bounds("files-keep-editing").is_some()
    });
    // Esc on the question keeps editing, as its button does.
    cx.simulate_keystrokes("escape");
    until(cx, "the question put away, the edit kept", |cx| {
        cx.debug_bounds("files-keep-editing").is_none()
            && cx.debug_bounds("files-unsaved").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "discard question", |cx| {
        cx.debug_bounds("files-keep-editing").is_some()
    });
    click(cx, "files-keep-editing");
    cx.simulate_keystrokes("escape");
    until(cx, "discard question again", |cx| {
        cx.debug_bounds("files-confirm-discard").is_some()
    });
    click(cx, "files-confirm-discard");
    until(cx, "read mode", |cx| {
        cx.debug_bounds("files-edit").is_some()
    });
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a ctrl-c");
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("original")
    );
    assert_eq!(std::fs::read(root.join("draft.txt")).unwrap(), b"original");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A file's draft survives opening another file and folder and coming
/// back to it.
#[gpui::test]
fn opening_another_file_keeps_the_previous_files_draft(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-draft-navigation");
    std::fs::write(root.join("draft.txt"), "original").unwrap();
    std::fs::write(root.join("other.txt"), "other").unwrap();
    std::fs::create_dir(root.join("folder")).unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, window, cx)
    });
    tree(cx, "file-row-draft.txt");
    click(cx, "file-row-draft.txt");
    until(cx, "viewer", |cx| cx.debug_bounds("files-edit").is_some());
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("kept draft");
    click(cx, "file-row-folder");
    until(cx, "the folder read", |cx| {
        cx.debug_bounds("files-note-Empty").is_some()
    });
    click(cx, "file-row-other.txt");
    until(cx, "the other file", |cx| {
        cx.debug_bounds("file-view-other.txt").is_some()
    });
    click(cx, "file-row-draft.txt");
    // The tab comes back as it was left: still editing, the draft in it.
    until(cx, "reopened", |cx| {
        cx.debug_bounds("files-unsaved").is_some()
    });
    click(cx, "files-save");
    until(cx, "draft saved", |_| {
        std::fs::read(root.join("draft.txt")).ok().as_deref() == Some(b"kept draft")
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Sound, video and PDF show what plays them without reading the file
/// first; every file the app does not show offers its own program and
/// Download. Here, where the window holds no web view, its own program
/// plays it (ADR 0006). Pressed, the program gets a complete copy, however
/// large: the copy's bytes are the file's, past the 64 MiB a read holds.
#[gpui::test]
fn media_and_other_files_open_in_their_own_program_whole(cx: &mut TestAppContext) {
    use ahjo_files_app::open::Show;
    use ahjo_files_app::store::kinds::Kind;
    use std::io::{Seek, SeekFrom, Write};
    if ahjo_app_kit::web_view::SHOWS_INSIDE {
        return;
    }
    let root = ahjo_testkit::fresh_dir("files-media");
    let downloads = ahjo_testkit::fresh_dir("files-media-downloads");
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/media");
    let media = [
        ("clip.mp4", Kind::Video),
        ("clip.webm", Kind::Video),
        ("clip.mov", Kind::Video),
        ("voice.mp3", Kind::Audio),
        ("voice.wav", Kind::Audio),
        ("voice.ogg", Kind::Audio),
        ("paper.pdf", Kind::Pdf),
        ("cube.glb", Kind::Model),
        ("scene.gltf", Kind::Model),
        ("crate.obj", Kind::Model),
        ("cube.fbx", Kind::Model),
        ("part.stl", Kind::Model),
    ];
    for entry in std::fs::read_dir(&fixtures).unwrap() {
        let entry = entry.unwrap();
        std::fs::copy(entry.path(), root.join(entry.file_name())).unwrap();
    }
    let models = fixtures.with_file_name("models");
    for model in [
        "cube.glb",
        "textured/scene.gltf",
        "crate.obj",
        "cube.fbx",
        "part.stl",
    ] {
        let at = models.join(model);
        std::fs::copy(&at, root.join(at.file_name().unwrap())).unwrap();
    }
    std::fs::write(root.join("gone.mp4"), b"not read").unwrap();
    // A file listed in one folder through a link to another folder of the
    // root, which no page of its folder may load, still opens whole.
    std::fs::create_dir(root.join("shelf")).unwrap();
    std::fs::create_dir(root.join("desk")).unwrap();
    std::fs::copy(fixtures.join("letter.docx"), root.join("shelf/kept.docx")).unwrap();
    std::os::unix::fs::symlink(root.join("shelf/kept.docx"), root.join("desk/linked.docx"))
        .unwrap();
    // Larger than any read of a file whole (64 MiB), sparse, its last
    // bytes marked so the copy's end can be checked.
    let huge_length = (64u64 << 20) + 4096;
    let mut huge = std::fs::File::create(root.join("huge.bin")).unwrap();
    huge.set_len(huge_length).unwrap();
    huge.seek(SeekFrom::End(-4)).unwrap();
    huge.write_all(b"tail").unwrap();
    drop(huge);
    let settings = root.join("settings.json");
    std::fs::write(
        &settings,
        serde_json::to_vec(&serde_json::json!({"files":{"download_folder":downloads}})).unwrap(),
    )
    .unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), Some(settings), w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    let shown = |cx: &mut VisualTestContext, name: &str| {
        page.read_with(cx, |p, _| {
            p.opened
                .as_ref()
                .filter(|o| o.name == name)
                .map(|o| o.show.clone())
        })
    };
    // Each press hands the program one more path: the copy it opened.
    let open_here = |cx: &mut VisualTestContext, name: &str| -> std::path::PathBuf {
        let before = cx.opened_paths().len();
        click(cx, "files-open-here");
        until(cx, "its program opened", |cx| {
            cx.opened_paths().len() > before
        });
        let copy = cx.opened_paths().last().unwrap().clone();
        assert_eq!(copy.file_name().unwrap(), name);
        assert!(copy.starts_with(std::env::temp_dir().join("ahjo-open")));
        copy
    };
    let mut copies = vec![];

    tree(cx, "file-row-clip.mp4");
    for (name, kind) in media {
        click(cx, leak(format!("file-row-{name}")));
        let words = match kind {
            Kind::Pdf => "empty-It shows in this computer's own reader",
            Kind::Model => "empty-It turns in this computer's own 3D viewer",
            _ => "empty-It plays in this computer's own player",
        };
        until(cx, "what plays it", |cx| {
            cx.debug_bounds(words).is_some()
                && cx.debug_bounds("viewer-download").is_some()
                && matches!(shown(cx, name), Some(Show::Media(k)) if k == kind)
        });
        let copy = open_here(cx, name);
        assert_eq!(
            std::fs::read(&copy).unwrap(),
            std::fs::read(root.join(name)).unwrap(),
            "{name}: its program gets the whole file"
        );
        copies.push(copy);
    }

    // Opened without reading: a file gone since the listing still shows
    // what plays it.
    std::fs::remove_file(root.join("gone.mp4")).unwrap();
    click(cx, "file-row-gone.mp4");
    until(cx, "what plays it, unread", |cx| {
        cx.debug_bounds("empty-It plays in this computer's own player")
            .is_some()
            && matches!(shown(cx, "gone.mp4"), Some(Show::Media(Kind::Video)))
    });

    // A Word document and an archive: not shown, their program a press
    // away, beside Download.
    for (name, words) in [
        ("letter.docx", "empty-937 B of binary, not shown here"),
        ("bundle.zip", "empty-147 B of binary, not shown here"),
    ] {
        click(cx, leak(format!("file-row-{name}")));
        until(cx, "not shown, with its program", |cx| {
            cx.debug_bounds(words).is_some()
                && cx.debug_bounds("files-open-here").is_some()
                && cx.debug_bounds("viewer-download").is_some()
        });
        let copy = open_here(cx, name);
        assert_eq!(
            std::fs::read(&copy).unwrap(),
            std::fs::read(root.join(name)).unwrap()
        );
        copies.push(copy);
    }

    let linked = root.canonicalize().unwrap().join("desk/linked.docx");
    let linked = linked.to_str().unwrap().to_owned();
    page.update_in(cx, |p, w, cx| p.open(p.here(linked), w, cx));
    until(cx, "the linked file, with its program", |cx| {
        cx.debug_bounds("empty-937 B of binary, not shown here")
            .is_some()
            && shown(cx, "linked.docx").is_some()
    });
    let copy = open_here(cx, "linked.docx");
    assert_eq!(
        std::fs::read(&copy).unwrap(),
        std::fs::read(root.join("shelf/kept.docx")).unwrap()
    );
    copies.push(copy);

    // Too large to read here: still its program, and Download, whole.
    click(cx, "file-row-huge.bin");
    until(cx, "too large, with its program", |cx| {
        cx.debug_bounds("empty-64 MB, too large to show here")
            .is_some()
            && cx.debug_bounds("files-open-here").is_some()
    });
    let copy = open_here(cx, "huge.bin");
    let whole = |path: &std::path::Path| {
        let mut file = std::fs::File::open(path).unwrap();
        let length = file.metadata().unwrap().len();
        let mut tail = [0u8; 4];
        file.seek(SeekFrom::End(-4)).unwrap();
        std::io::Read::read_exact(&mut file, &mut tail).unwrap();
        (length, tail)
    };
    assert_eq!(whole(&copy), (huge_length, *b"tail"), "the copy is whole");
    copies.push(copy);
    click(cx, "viewer-download");
    let destination = downloads.join("huge.bin");
    let notice = format!("Downloaded to {}", destination.display());
    until(cx, "downloaded whole", |cx| status(&shell, cx) == notice);
    assert_eq!(whole(&destination), (huge_length, *b"tail"));

    drop(running);
    for copy in copies {
        // Its folder for this open, the only one of this test's.
        std::fs::remove_dir_all(copy.parent().unwrap()).unwrap();
    }
    std::fs::remove_dir_all(root).unwrap();
    std::fs::remove_dir_all(downloads).unwrap();
}

/// A player that cannot play its file says so on the file it played, with
/// the file's own program a press away; what it says late, of a file no
/// longer open, changes nothing.
#[gpui::test]
fn a_player_that_cannot_play_says_so_on_its_own_file(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-cannot-play");
    std::fs::write(root.join("a.avi"), b"RIFF").unwrap();
    std::fs::write(root.join("b.avi"), b"RIFF").unwrap();
    std::fs::write(root.join("scene.gltf"), br#"{"asset":{"version":"2.0"}}"#).unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    let (node, said) = page.read_with(cx, |p, _| (p.tree.node.clone(), p.said.clone()));
    let folder = root.canonicalize().unwrap();
    let folder = folder.to_str().unwrap();
    // As the player page posts it, from its own host.
    let host = |cx: &mut VisualTestContext, name: &str| {
        let reach = page.read_with(cx, |p, cx| p.host.reach(cx)).unwrap();
        let url = ahjo_files_app::live::Live::default()
            .play(&node, folder, name, 1, false, "#000000", reach);
        url.split("://")
            .nth(1)
            .unwrap()
            .split('/')
            .next()
            .unwrap()
            .to_owned()
    };
    let cannot = |site: &str, name: &str, open_id: u64| {
        format!(
            "ahjo-files:{}",
            serde_json::json!({"site": site, "name": name, "open_id": open_id,
                "failed": "media", "code": 4, "message": "DEMUXER_ERROR"})
        )
    };
    let open_id =
        |cx: &mut VisualTestContext| page.read_with(cx, |p, _| p.opened.as_ref().unwrap().open_id);
    tree(cx, "file-row-a.avi");
    click(cx, "file-row-a.avi");
    until(cx, "a.avi open", |cx| {
        cx.debug_bounds("viewer-download").is_some()
    });
    let a_site = host(cx, "a.avi");
    let first = open_id(cx);
    said.try_send(cannot(&a_site, "a.avi", first)).unwrap();
    let why = "empty-a.avi does not play here: this view does not play its format";
    until(cx, "why, with its program", |cx| {
        cx.debug_bounds(why).is_some() && cx.debug_bounds("files-open-here").is_some()
    });
    click(cx, "file-row-b.avi");
    until(cx, "b.avi open", |cx| {
        cx.debug_bounds("empty-It plays in this computer's own player")
            .is_some()
    });
    // a.avi's player, late: b.avi is open now.
    said.try_send(cannot(&a_site, "a.avi", first)).unwrap();
    cx.run_until_parked();
    page.read_with(cx, |p, _| {
        let o = p.opened.as_ref().unwrap();
        assert_eq!(o.name, "b.avi");
        assert_eq!(o.cannot_show, None);
    });
    // a.avi opened again plays afresh: what its first player says, late,
    // is about that open, not this one; what this one's says shows.
    click(cx, "file-row-a.avi");
    until(cx, "a.avi open again", |cx| {
        cx.debug_bounds("empty-It plays in this computer's own player")
            .is_some()
            && page.read_with(cx, |p, _| p.opened.as_ref().unwrap().name == "a.avi")
    });
    let again = open_id(cx);
    assert_ne!(again, first);
    said.try_send(cannot(&a_site, "a.avi", first)).unwrap();
    cx.run_until_parked();
    page.read_with(cx, |p, _| {
        assert_eq!(p.opened.as_ref().unwrap().cannot_show, None)
    });
    said.try_send(cannot(&a_site, "a.avi", again)).unwrap();
    until(cx, "why, for this open", |cx| {
        cx.debug_bounds(why).is_some()
    });
    // A model's page that could not load it says why the same way.
    click(cx, "file-row-scene.gltf");
    until(cx, "scene.gltf open", |cx| {
        cx.debug_bounds("empty-It turns in this computer's own 3D viewer")
            .is_some()
    });
    let model = format!(
        "ahjo-files:{}",
        serde_json::json!({"site": a_site, "name": "scene.gltf", "open_id": open_id(cx),
            "failed": "model", "why": "scene.bin is not there or could not be read"})
    );
    said.try_send(model).unwrap();
    until(cx, "why the model did not load, with its program", |cx| {
        cx.debug_bounds(
            "empty-scene.gltf does not show here: scene.bin is not there or could not be read",
        )
        .is_some()
            && cx.debug_bounds("files-open-here").is_some()
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A picture read whole that this computer cannot decode says why, with
/// its own program and Download beside it, as any file not shown does.
#[gpui::test]
fn a_picture_that_does_not_decode_offers_its_own_program(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-undecoded");
    std::fs::write(root.join("broken.png"), b"not a png at all").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    tree(cx, "file-row-broken.png");
    click(cx, "file-row-broken.png");
    until(cx, "why, with its program and Download", |cx| {
        page.read_with(cx, |p, _| {
            p.opened.as_ref().is_some_and(
                |o| matches!(&o.show, ahjo_files_app::open::Show::Not(why) if why.starts_with("It cannot be shown here: ")),
            )
        }) && cx.debug_bounds("files-open-here").is_some()
            && cx.debug_bounds("viewer-download").is_some()
    });
    assert!(cx.debug_bounds("files-failed").is_none());
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// An icon whose pictures are RGB PNGs, as Pillow writes them, shows its
/// largest picture.
#[gpui::test]
fn an_icon_of_rgb_pngs_shows_its_largest(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-icon");
    std::fs::write(root.join("rgb.ico"), include_bytes!("rgb-icon.ico")).unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    tree(cx, "file-row-rgb.ico");
    click(cx, "file-row-rgb.ico");
    until(cx, "the icon shown or not", |cx| {
        page.read_with(cx, |p, _| {
            p.opened
                .as_ref()
                .is_some_and(|o| !matches!(o.show, ahjo_files_app::open::Show::Reading))
        })
    });
    page.read_with(cx, |p, _| match &p.opened.as_ref().unwrap().show {
        ahjo_files_app::open::Show::Picture { natural, .. } => {
            assert_eq!((natural.w, natural.h), (48., 48.))
        }
        ahjo_files_app::open::Show::Not(why) => panic!("the icon is not shown: {why}"),
        _ => panic!("the icon is not shown as a picture"),
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// An icon whose largest PNG is broken says that is why it is not shown.
#[gpui::test]
fn an_icon_whose_png_is_broken_says_so(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-icon");
    let mut icon = include_bytes!("rgb-icon.ico").to_vec();
    // The largest PNG ends the file: its colour type becomes one PNG lacks.
    let png = icon.windows(4).rposition(|w| w == b"\x89PNG").unwrap();
    let at = png + 25;
    assert_eq!(icon[at], 2, "an RGB PNG");
    icon[at] = 7;
    std::fs::write(root.join("rgb.ico"), icon).unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    tree(cx, "file-row-rgb.ico");
    click(cx, "file-row-rgb.ico");
    until(cx, "the icon shown or not", |cx| {
        page.read_with(cx, |p, _| {
            p.opened
                .as_ref()
                .is_some_and(|o| !matches!(o.show, ahjo_files_app::open::Show::Reading))
        })
    });
    page.read_with(cx, |p, _| match &p.opened.as_ref().unwrap().show {
        ahjo_files_app::open::Show::Not(why) => {
            assert!(why.contains("the icon's largest PNG"), "{why}")
        }
        ahjo_files_app::open::Show::Failed(why) => panic!("it failed: {why}"),
        _ => panic!("a broken icon is shown"),
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// The list's keys pick rows, open and close folders, open files and copy
/// a path.
#[gpui::test]
fn the_list_takes_the_key_map(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-keys");
    std::fs::create_dir(root.join("b")).unwrap();
    std::fs::write(root.join("b/inner.txt"), "inner").unwrap();
    std::fs::create_dir(root.join("aa")).unwrap();
    std::fs::write(root.join("aa/deep.txt"), "deep").unwrap();
    std::fs::write(root.join("a.txt"), "a").unwrap();
    std::fs::write(root.join("z.txt"), "z").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    tree(cx, "file-row-z.txt");
    cx.simulate_keystrokes("end ctrl-shift-c");
    let text = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(text.as_deref(), root.join("z.txt").to_str());
    cx.simulate_keystrokes("enter");
    until(cx, "viewer", |cx| {
        cx.debug_bounds("file-view-z.txt").is_some()
    });
    // Enter took the keyboard to the file; Ctrl+Shift+E brings it back.
    cx.simulate_keystrokes("ctrl-shift-e up enter");
    until(cx, "the row above", |cx| {
        cx.debug_bounds("file-view-a.txt").is_some()
    });
    cx.simulate_keystrokes("ctrl-shift-e up right");
    until(cx, "a folder opened by key", |cx| {
        cx.debug_bounds("file-row-inner.txt").is_some()
    });
    cx.simulate_keystrokes("left");
    until(cx, "and closed", |cx| {
        cx.debug_bounds("file-row-inner.txt").is_none()
    });
    // Down straight after a folder opens goes into it, however soon its
    // contents come.
    cx.simulate_keystrokes("up right down");
    until(cx, "into the folder just opened", |cx| {
        cx.debug_bounds("picked-deep.txt").is_some()
    });
    cx.simulate_keystrokes("up left down");
    until(cx, "back on b", |cx| cx.debug_bounds("picked-b").is_some());
    cx.simulate_keystrokes("left left");
    until(cx, "the root closed", |cx| {
        cx.debug_bounds("file-row-z.txt").is_none()
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Escape, or a click elsewhere, closes the menu without acting.
#[gpui::test]
fn escape_or_a_click_elsewhere_closes_the_menu(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-menu");
    std::fs::write(root.join("note.txt"), "text").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    tree(cx, "file-row-note.txt");
    menu_on(cx, "file-row-note.txt");
    cx.simulate_keystrokes("escape");
    until(cx, "menu dismissed", |cx| {
        cx.debug_bounds("menu-label-Copy path").is_none()
    });
    menu_on(cx, "file-row-note.txt");
    click(cx, "files-viewer");
    until(cx, "menu closed", |cx| {
        cx.debug_bounds("menu-label-Copy path").is_none()
    });
    assert!(root.join("note.txt").exists());
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui::test]
fn a_reload_keeps_the_tree_on_its_device(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-reload");
    let running = start(root.clone());
    let settings = root.join("settings.json");
    let away = "http://127.0.0.1:9";
    let saved = serde_json::json!({
        "others": [away],
        "nodes": {"away-node": {"device": "rig", "environment": "linux", "address": away}},
        "files": {"tree": {
            "node": "away-node",
            "open": ["/example/models"],
            "selected": "/example/models/m.glb"
        }}
    });
    std::fs::write(&settings, serde_json::to_vec(&saved).unwrap()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), Some(settings), w, cx)
    });
    until(cx, "Files", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("files")
    });
    until(cx, "away device", |cx| {
        cx.debug_bounds("files-note-The device does not answer")
            .is_some()
    });
    let kept = kept(&shell, cx);
    assert_eq!(kept.tree.node, "away-node");
    assert_eq!(kept.tree.open, ["/example/models"]);
    assert_eq!(kept.tree.selected.as_deref(), Some("/example/models/m.glb"));
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Files was left on a node that is in the settings no more: it starts on
/// one that is.
#[gpui::test]
fn a_list_kept_on_a_node_that_is_gone_starts_on_another(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-gone-node");
    let running = start(root.clone());
    let settings = root.join("settings.json");
    let saved = serde_json::json!({"files": {"tree": {"node": "gone", "open": []}}});
    std::fs::write(&settings, serde_json::to_vec(&saved).unwrap()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), Some(settings), w, cx)
    });
    until(cx, "the node that is there", |cx| {
        kept(&shell, cx).tree.node == running.id
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A page beside which Files shows in the panel.
struct TerminalPage;
impl ahjo_app_kit::Page for TerminalPage {
    const ID: &'static str = "sessions";
    const TITLE: &'static str = "Terminals";
}
impl gpui::Render for TerminalPage {
    fn render(
        &mut self,
        _: &mut gpui::Window,
        _: &mut gpui::Context<Self>,
    ) -> impl gpui::IntoElement {
        gpui::div()
    }
}
fn terminal(
    host: ahjo_app_kit::Host,
    window: &mut gpui::Window,
    cx: &mut gpui::App,
) -> ahjo_app_kit::Mounted {
    ahjo_app_kit::mount(host, window, cx, |_, _, _| TerminalPage)
}

/// A long rendered document stays in the terminal's side pane and scrolls.
#[gpui::test]
fn markdown_beside_terminal_scrolls_inside_its_border(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-beside-markdown");
    let file = root.join("long.md");
    std::fs::write(
        &file,
        (0..120)
            .map(|n| format!("Paragraph {n}: text in a long document.\n\n"))
            .collect::<String>(),
    )
    .unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[terminal, ahjo_files_app::build], Some(url), None, w, cx)
    });
    until(cx, "node linked", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == ahjo_app_kit::link::client::LinkState::Open
        })
    });
    let host = shell.read_with(cx, |s, _| {
        ahjo_app_kit::Host::new(s.hub()).for_page("sessions", &[])
    });
    cx.update(|_, cx| {
        host.ask(
            ahjo_app_kit::Ask::OpenPath {
                node: ahjo_core::NodeId(running.id.clone()),
                path: file.to_string_lossy().into_owned(),
                beside: true,
            },
            cx,
        )
        .unwrap()
    });
    let viewport = ahjo_testkit::app::held_still(cx, "files-markdown-rendered");
    let viewer = cx.debug_bounds("files-viewer").unwrap();
    let before = cx.debug_bounds("files-markdown-content").unwrap();
    assert!(viewport.top() >= viewer.top() && viewport.bottom() <= viewer.bottom());
    assert!(
        before.size.height > viewport.size.height,
        "document exceeds the viewport"
    );
    cx.simulate_event(gpui::ScrollEvent {
        position: viewport.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(gpui::px(0.), gpui::px(-500.))),
        modifiers: Modifiers::none(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    cx.run_until_parked();
    let after = cx.debug_bounds("files-markdown-content").unwrap();
    assert!(
        after.top() < before.top(),
        "scroll moves the document within its viewport"
    );
    let viewport_after = cx.debug_bounds("files-markdown-rendered").unwrap();
    assert_eq!(viewport, viewport_after);
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A beside ask leaves the terminal shown and switching files keeps the draft.
#[gpui::test]
fn open_path_beside_keeps_the_terminal_and_the_draft(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-beside");
    std::fs::write(root.join("first.txt"), "first").unwrap();
    std::fs::write(root.join("second.txt"), "second").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[terminal, ahjo_files_app::build], Some(url), None, w, cx)
    });
    until(cx, "terminal shown", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("sessions")
    });
    until(cx, "node linked", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == ahjo_app_kit::link::client::LinkState::Open
        })
    });
    let host = shell.read_with(cx, |s, _| {
        ahjo_app_kit::Host::new(s.hub()).for_page("sessions", &[])
    });
    let ask = |path: std::path::PathBuf| ahjo_app_kit::Ask::OpenPath {
        node: ahjo_core::NodeId(running.id.clone()),
        path: path.to_string_lossy().into_owned(),
        beside: true,
    };
    cx.update(|_, cx| host.ask(ask(root.join("first.txt")), cx).unwrap());
    until(cx, "first viewer", |cx| {
        cx.debug_bounds("file-view-first.txt").is_some() && cx.debug_bounds("files-edit").is_some()
    });
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("sessions"));
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("draft");
    let unsaved = shell.read_with(cx, |s, cx| s.hub().read(cx).unsaved(cx));
    assert!(
        unsaved
            .iter()
            .any(|(page, label)| *page == "files" && label.contains("first.txt")),
        "{unsaved:?}"
    );
    assert!(!cx.simulate_close(), "the beside draft holds the window");
    until(cx, "close confirmation", |cx| {
        cx.debug_bounds("close-stay").is_some()
    });
    click(cx, "close-stay");
    cx.update(|window, cx| shell.update(cx, |shell, cx| shell.show(0, window, cx)));
    until(cx, "terminal restored", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("sessions")
    });
    cx.update(|_, cx| host.ask(ask(root.join("second.txt")), cx).unwrap());
    until(cx, "second viewer", |cx| {
        cx.debug_bounds("file-view-second.txt").is_some() && cx.debug_bounds("files-edit").is_some()
    });
    cx.update(|_, cx| host.ask(ask(root.join("first.txt")), cx).unwrap());
    // The tab comes back as it was left: still editing, the draft in it.
    until(cx, "first again", |cx| {
        cx.debug_bounds("file-view-first.txt").is_some()
            && cx.debug_bounds("files-unsaved").is_some()
    });
    click(cx, "files-save");
    until(cx, "draft saved", |_| {
        std::fs::read(root.join("first.txt")).ok().as_deref() == Some(b"draft")
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A find answers as typed, by names under every root; stale answers are
/// dropped; a find in the text goes to its line; more than fit says so.
#[gpui::test]
fn find_updates_as_typed_shows_paths_lines_and_truncation(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-find-live");
    std::fs::create_dir(root.join("sub")).unwrap();
    std::fs::write(root.join("sub/readme.md"), "read me").unwrap();
    std::fs::write(root.join("sub/realm.txt"), "other").unwrap();
    let text = format!(
        "{}line marker\n{}",
        "blank\n".repeat(11),
        "tail\n".repeat(80)
    );
    std::fs::write(root.join("sub/a.rs"), text).unwrap();
    for n in 0..55 {
        std::fs::write(root.join(format!("capword-{n:02}.txt")), "x").unwrap();
    }
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    tree(cx, "file-row-sub");
    let page = SEARCH_PAGE.with(|page| page.borrow().as_ref().unwrap().clone());
    cx.simulate_keystrokes("/");
    cx.simulate_input("rea");
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "first results", |cx| {
        cx.debug_bounds("hit-readme.md").is_some() && cx.debug_bounds("hit-realm.txt").is_some()
    });
    let old_revision = page.read_with(cx, |p, _| p.find.as_ref().unwrap().revision);
    cx.simulate_input("d");
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "new results", |cx| {
        cx.debug_bounds("hit-readme.md").is_some() && cx.debug_bounds("hit-realm.txt").is_none()
    });
    page.update(cx, |p, cx| {
        p.find.as_mut().unwrap().answer(
            old_revision,
            Ok(ahjo_files_contract::Matches {
                matches: vec![ahjo_files_contract::Match {
                    path: "/stale".into(),
                    name: "stale".into(),
                    line: None,
                    text: None,
                }],
                truncated: false,
            }),
        );
        cx.notify();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("hit-readme.md").is_some());
    assert!(cx.debug_bounds("hit-stale").is_none());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("line marker");
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "a find in the text offered", |cx| {
        cx.debug_bounds("files-in-text").is_some()
    });
    click(cx, "files-in-text");
    until(cx, "content result", |cx| {
        cx.debug_bounds("hit-a.rs:12").is_some()
    });
    click(cx, "hit-a.rs:12");
    until(cx, "line 12 selected, lines above it in view", |cx| {
        page.read_with(cx, |p, cx| {
            let code = p.code.read(cx);
            code.selected_lines() == Some((12, 12)) && code.top_line() == 8
        })
    });
    click(cx, "files-search");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("capword");
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "truncation note", |cx| {
        cx.debug_bounds("files-note-Only the first 50; type more of it")
            .is_some()
    });
    click(cx, "files-search");
    cx.simulate_keystrokes("escape");
    until(cx, "the tree again", |cx| {
        cx.debug_bounds("file-row-sub").is_some()
            && page.read_with(cx, |p, cx| p.query.read(cx).text.is_empty())
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui::test]
fn find_shows_a_hit_in_the_tree_and_its_text(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-find");
    std::fs::create_dir(root.join("nested")).unwrap();
    std::fs::write(root.join("nested/needle.txt"), "found").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    tree(cx, "file-row-nested");
    cx.simulate_keystrokes("/");
    cx.simulate_input("needle");
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "search result", |cx| {
        cx.debug_bounds("hit-needle.txt").is_some()
    });
    menu_on(cx, "hit-needle.txt");
    menu(cx, "Copy path");
    assert_eq!(
        cx.read_from_clipboard().and_then(|v| v.text()),
        Some(
            root.join("nested/needle.txt")
                .to_string_lossy()
                .into_owned()
        )
    );
    menu_on(cx, "hit-needle.txt");
    menu(cx, "Show in tree");
    until(cx, "matched file in its folder", |cx| {
        cx.debug_bounds("picked-needle.txt").is_some()
    });
    click(cx, "file-row-needle.txt");
    until(cx, "viewer", |cx| cx.debug_bounds("files-edit").is_some());
    cx.simulate_keystrokes("/");
    cx.simulate_input("found");
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "a find in the text offered", |cx| {
        cx.debug_bounds("files-in-text").is_some()
    });
    cx.simulate_keystrokes("down enter");
    until(cx, "content result", |cx| {
        cx.debug_bounds("hit-needle.txt:1").is_some()
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A stale save keeps both the outside change and the user's draft.
#[gpui::test]
fn conflicting_save_can_write_a_separate_copy(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-conflict");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    tree(cx, "file-row-note.txt");
    click(cx, "file-row-note.txt");
    until(cx, "viewer", |cx| cx.debug_bounds("files-edit").is_some());
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("my draft");
    std::fs::write(root.join("note.txt"), "other edit").unwrap();
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "conflict", |cx| {
        cx.debug_bounds("conflict-copy").is_some()
    });
    click(cx, "conflict-copy");
    until(cx, "copy saved", |_| {
        std::fs::read(root.join("note (mine).txt")).ok().as_deref() == Some(b"my draft")
    });
    until(cx, "saved copy appears in the list", |cx| {
        cx.debug_bounds("file-row-note (mine).txt").is_some()
    });
    assert_eq!(std::fs::read(root.join("note.txt")).unwrap(), b"other edit");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Esc on the question before an edited tab closes keeps the tab and the
/// edit, asking nothing more; a save puts the question away, so none is
/// left about a file already saved (ahjo-2jmy).
#[gpui::test]
fn the_closing_question_ends_with_esc_or_a_save(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-closing-question");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    tree(cx, "file-row-note.txt");
    click(cx, "file-row-note.txt");
    until(cx, "viewer", |cx| cx.debug_bounds("files-edit").is_some());
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("my draft");
    let asked = |cx: &mut VisualTestContext| cx.debug_bounds("files-closing").is_some();
    cx.simulate_keystrokes("ctrl-w");
    until(cx, "asked before closing", asked);
    cx.simulate_keystrokes("escape");
    until(cx, "the question put away", |cx| !asked(cx));
    assert!(cx.debug_bounds("files-keep-editing").is_none());
    assert!(cx.debug_bounds("files-unsaved").is_some());

    cx.simulate_keystrokes("ctrl-w");
    until(cx, "asked again", asked);
    std::fs::write(root.join("note.txt"), "other edit").unwrap();
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "conflict", |cx| {
        cx.debug_bounds("conflict-copy").is_some()
    });
    click(cx, "conflict-copy");
    until(cx, "the copy saved and shown", |cx| {
        cx.debug_bounds("file-view-note (mine).txt").is_some()
    });
    assert!(!asked(cx));
    assert!(cx.debug_bounds("files-keep-editing").is_none());
    assert_eq!(
        std::fs::read(root.join("note (mine).txt")).unwrap(),
        b"my draft"
    );
    assert_eq!(std::fs::read(root.join("note.txt")).unwrap(), b"other edit");

    // The discard question goes with a save too.
    // The keyboard goes back into the text with a click under its name.
    let name = cx.debug_bounds("file-view-note (mine).txt").unwrap();
    cx.simulate_click(
        gpui::point(name.center().x, name.bottom() + gpui::px(60.)),
        gpui::Modifiers::none(),
    );
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("more");
    until(cx, "unsaved again", |cx| {
        cx.debug_bounds("files-unsaved").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "asked before discarding", |cx| {
        cx.debug_bounds("files-keep-editing").is_some()
    });
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "saved, and nothing asked", |cx| {
        cx.debug_bounds("files-keep-editing").is_none()
            && std::fs::read(root.join("note (mine).txt")).unwrap() == b"more"
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Save on the closing question closes the tab with that save only: one
/// that fails leaves it open, and so does a later save that works
/// (ahjo-yjuz).
#[cfg(unix)]
#[gpui::test]
fn a_save_and_close_that_failed_closes_nothing_later(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let root = ahjo_testkit::fresh_dir("files-close-failed");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    tree(cx, "file-row-note.txt");
    click(cx, "file-row-note.txt");
    until(cx, "viewer", |cx| cx.debug_bounds("files-edit").is_some());
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("my draft");
    cx.simulate_keystrokes("ctrl-w");
    until(cx, "asked before closing", |cx| {
        cx.debug_bounds("files-closing").is_some()
    });
    // A save makes its new file beside the old one: not in this folder.
    let lock = |mode| {
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    lock(0o555);
    click(cx, "files-close-save");
    until(cx, "the save refused", |cx| {
        cx.debug_bounds("files-unsaved").is_some()
            && cx.debug_bounds("files-closing").is_none()
            && page.read_with(cx, |p, _| {
                p.opened.as_ref().is_some_and(|o| o.saving.is_none())
            })
    });
    lock(0o755);
    assert_eq!(std::fs::read(root.join("note.txt")).unwrap(), b"before");
    page.update(cx, |p, cx| p.save(cx));
    until(cx, "the later save answered", |cx| {
        page.read_with(cx, |p, _| p.drafts.is_empty())
    });
    assert_eq!(std::fs::read(root.join("note.txt")).unwrap(), b"my draft");
    assert!(page.read_with(cx, |p, _| p.opened.is_some() && p.tabs.open.len() == 1));
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// The Files page alone on `running`, with an edit begun in each of `names`
/// in turn: the last one is shown, the keyboard in its text.
fn with_edits<'a>(
    cx: &'a mut TestAppContext,
    running: &Served<()>,
    names: &[&str],
) -> (
    gpui::Entity<ahjo_files_app::FilesPage>,
    &'a mut VisualTestContext,
) {
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    for name in names {
        let row = leak(format!("file-row-{name}"));
        tree(cx, row);
        click(cx, row);
        begin_edit(cx, &page, name);
    }
    (page, cx)
}
/// Replaces the text of the file `name`, being opened in `page`, with
/// "edited".
fn begin_edit(
    cx: &mut VisualTestContext,
    page: &gpui::Entity<ahjo_files_app::FilesPage>,
    name: &str,
) {
    until(cx, "read", |cx| {
        page.read_with(cx, |p, _| {
            let o = p.opened.as_ref();
            o.is_some_and(|o| o.name == name && o.editable())
        }) && cx.debug_bounds("files-edit").is_some()
    });
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("edited");
    until(cx, "unsaved", |cx| {
        cx.debug_bounds("files-unsaved").is_some()
    });
}
/// Presses a key without letting the app take an answer from the node, as
/// `simulate_keystrokes` would.
fn press(cx: &mut VisualTestContext, key: &'static str) {
    let key = gpui::Keystroke::parse(key).unwrap();
    cx.update(|window, cx| window.dispatch_keystroke(key, cx));
}
fn text_of(cx: &mut VisualTestContext, page: &gpui::Entity<ahjo_files_app::FilesPage>) -> String {
    page.read_with(cx, |p, cx| p.code.read(cx).text().to_owned())
}
fn key_of(running: &Served<()>, root: &std::path::Path, name: &str) -> (String, String) {
    let path = root.join(name).to_string_lossy().into_owned();
    (running.id.clone(), path)
}

/// What Esc or Save-and-close asked of one file's save is done to that
/// file, whichever is shown when the save lands (ahjo-yjuz).
#[gpui::test]
fn what_follows_a_save_stays_with_its_file(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-after-save");
    for name in ["one.txt", "two.txt"] {
        std::fs::write(root.join(name), "before").unwrap();
    }
    let running = start(root.clone());
    let (page, cx) = with_edits(cx, &running, &["two.txt", "one.txt"]);
    let (one, two) = (
        key_of(&running, &root, "one.txt"),
        key_of(&running, &root, "two.txt"),
    );
    page.update(cx, |p, cx| p.save(cx));
    press(cx, "escape");
    page.update_in(cx, |p, w, cx| p.show_tab(two.clone(), w, cx));
    until(cx, "the first saved", |cx| {
        page.read_with(cx, |p, _| !p.drafts.contains_key(&one))
    });
    cx.run_until_parked();
    page.read_with(cx, |p, _| {
        let shown = p.opened.as_ref().unwrap();
        assert_eq!(shown.key(), two);
        assert!(shown.editing && shown.asks.is_none());
    });
    page.update_in(cx, |p, w, cx| p.show_tab(one.clone(), w, cx));
    until(cx, "the first, no longer edited", |cx| {
        cx.debug_bounds("file-view-one.txt").is_some() && cx.debug_bounds("files-edit").is_some()
    });

    // The other closes with its save, though this one is saved meanwhile.
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("again");
    page.update_in(cx, |p, w, cx| {
        p.close_tab(two.clone(), w, cx);
        p.close_saving(true, w, cx);
        p.show_tab(one.clone(), w, cx);
        p.save(cx);
    });
    until(cx, "both saved", |cx| {
        page.read_with(cx, |p, _| p.drafts.is_empty())
    });
    page.read_with(cx, |p, _| {
        let open: Vec<_> = p.tabs.open.iter().map(|t| t.key.clone()).collect();
        assert_eq!(open, std::slice::from_ref(&one));
        assert_eq!(p.opened.as_ref().unwrap().key(), one);
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A save's answer is about the edit it sent, whatever text is shown when
/// it comes: a file opened again and not read yet loses no edit to a save
/// that fails, and takes none of another file's text from one that lands
/// (ahjo-yjuz).
#[cfg(unix)]
#[gpui::test]
fn a_save_answered_before_its_file_is_read_again_keeps_the_edit(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let root = ahjo_testkit::fresh_dir("files-answer-early");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    let running = start(root.clone());
    let (page, cx) = with_edits(cx, &running, &["note.txt"]);
    let note = key_of(&running, &root, "note.txt");
    let lock = |mode| {
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    // Left and opened again before the answer, an empty text in between.
    let reopened = |cx: &mut VisualTestContext| {
        page.update_in(cx, |p, w, cx| {
            p.save(cx);
            p.opened = None;
            p.code.update(cx, |c, cx| c.set("", cx));
            p.open(p.here(note.1.clone()), w, cx);
        });
    };
    let settled = |cx: &mut VisualTestContext| {
        until(cx, "read again", |cx| {
            page.read_with(cx, |p, _| p.opened.as_ref().is_some_and(|o| o.whole()))
        });
    };
    let shell = cx.update(|w, _| w.root::<ahjo_app_shell::Shell>().flatten().unwrap());
    let before = said_at(&shell, cx);
    lock(0o555);
    reopened(cx);
    until(cx, "the save refused", |cx| said_at(&shell, cx) != before);
    settled(cx);
    lock(0o755);
    assert_eq!(text_of(cx, &page), "edited");
    assert_eq!(
        page.read_with(cx, |p, _| p.drafts.get(&note).map(|d| d.text.clone())),
        Some("edited".into())
    );

    reopened(cx);
    until(cx, "saved, nothing left unsaved", |cx| {
        page.read_with(cx, |p, _| p.drafts.is_empty())
    });
    settled(cx);
    until(cx, "the text saved", |cx| text_of(cx, &page) == "edited");
    assert_eq!(std::fs::read(root.join("note.txt")).unwrap(), b"edited");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// What [`Late`] holds back of a request for note.txt.
#[derive(Clone, Copy, PartialEq)]
enum Holds {
    /// The request: the node has not heard it.
    Request,
    /// The node's answer: it did what was asked.
    Answer,
}

/// Stands between the app and its node, and holds back the first request
/// for note.txt made each time it is `armed`.
struct Late {
    url: String,
    armed: Arc<AtomicBool>,
    /// How many it has held back so far.
    held: Arc<AtomicUsize>,
    /// How many of those, in their order, it lets go on.
    release: Arc<AtomicUsize>,
}
impl Late {
    /// Holds the answers to reads.
    fn before(node: &str) -> Self {
        Self::holding(node, "GET", Holds::Answer)
    }
    fn holding(node: &str, method: &'static str, holds: Holds) -> Self {
        use std::io::{Read, Write};
        use std::net::{Shutdown, TcpListener, TcpStream};
        let node = node.trim_start_matches("http://").to_owned();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let late = Late {
            url: format!("http://{}", listener.local_addr().unwrap()),
            armed: Default::default(),
            held: Default::default(),
            release: Default::default(),
        };
        let (armed, held) = (late.armed.clone(), late.held.clone());
        let release = late.release.clone();
        let waits = move |place: usize| {
            held.fetch_max(place, SeqCst);
            while release.load(SeqCst) < place {
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
        };
        let count = Arc::new(AtomicUsize::new(0));
        std::thread::spawn(move || {
            for app in listener.incoming() {
                let (Ok(mut app), Ok(mut to)) = (app, TcpStream::connect(&node)) else {
                    return;
                };
                let (mut from, mut back) = (to.try_clone().unwrap(), app.try_clone().unwrap());
                // The place in the order of what is held on this connection;
                // 0 is let through.
                let place = Arc::new(AtomicUsize::new(0));
                let (armed, count) = (armed.clone(), count.clone());
                let (places, waits_too) = (place.clone(), waits.clone());
                std::thread::spawn(move || {
                    let mut buf = [0; 16384];
                    while let Ok(n @ 1..) = app.read(&mut buf) {
                        let asked = String::from_utf8_lossy(&buf[..n]);
                        let line = asked.lines().next().unwrap_or_default();
                        if line.starts_with(method) && line.contains("note.txt") {
                            let is_held = armed.swap(false, SeqCst);
                            let at = if is_held {
                                count.fetch_add(1, SeqCst) + 1
                            } else {
                                0
                            };
                            match holds {
                                Holds::Request => waits_too(at),
                                Holds::Answer => places.store(at, SeqCst),
                            }
                        }
                        if to.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                    let _ = to.shutdown(Shutdown::Both);
                });
                let waits = waits.clone();
                std::thread::spawn(move || {
                    let mut buf = [0; 16384];
                    while let Ok(n @ 1..) = from.read(&mut buf) {
                        waits(place.load(SeqCst));
                        if back.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                    let _ = back.shutdown(Shutdown::Both);
                });
            }
        });
        late
    }
    /// Waits until it has held back `count`.
    fn holds(&self, cx: &mut VisualTestContext, count: usize) {
        until(cx, "held back", |_| self.held.load(SeqCst) == count);
    }
}

/// Gives what was let go time to reach the app.
fn settle(cx: &mut VisualTestContext) {
    for _ in 0..30 {
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
}

/// A file read before a save landed, answered after it was read again, does
/// not put the text from before back.
#[gpui::test]
fn a_read_answered_late_does_not_put_the_old_text_back(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-read-late");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    let mut running = start(root.clone());
    let late = Late::before(&running.url);
    running.url = late.url.clone();
    let (page, cx) = with_edits(cx, &running, &["note.txt"]);
    let note = root.join("note.txt").to_string_lossy().into_owned();
    late.armed.store(true, SeqCst);
    page.update_in(cx, |p, w, cx| {
        p.opened = None;
        p.open(p.here(note), w, cx);
    });
    late.holds(cx, 1);
    page.update(cx, |p, cx| p.save(cx));
    until(cx, "saved and read again", |cx| {
        page.read_with(cx, |p, _| {
            p.drafts.is_empty() && p.opened.as_ref().is_some_and(|o| o.whole())
        })
    });
    assert_eq!(text_of(cx, &page), "edited");
    late.release.store(1, SeqCst);
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        cx.run_until_parked();
        assert_eq!(text_of(cx, &page), "edited");
    }
    assert_eq!(on_disk(&root), "edited");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A letter being composed when a save lands stays, as an edit not saved
/// (ahjo-yjuz).
#[gpui::test]
fn a_letter_composed_while_a_save_lands_stays(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let root = ahjo_testkit::fresh_dir("files-composed");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    let running = start(root.clone());
    let (page, cx) = with_edits(cx, &running, &["note.txt"]);
    let code = page.read_with(cx, |p, _| p.code.clone());
    page.update(cx, |p, cx| p.save(cx));
    code.update_in(cx, |c, w, cx| {
        c.replace_and_mark_text_in_range(None, "´", None, w, cx)
    });
    until(cx, "the save landed", |cx| {
        page.read_with(cx, |p, _| p.opened.as_ref().unwrap().saving.is_none())
    });
    assert_eq!(std::fs::read(root.join("note.txt")).unwrap(), b"edited");
    assert_eq!(text_of(cx, &page), "edited´");
    code.update_in(cx, |c, w, cx| c.replace_text_in_range(None, "é", w, cx));
    until(cx, "the letter unsaved", |cx| {
        cx.debug_bounds("files-unsaved").is_some()
    });
    assert_eq!(text_of(cx, &page), "editedé");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Discard while a save is on its way goes back to the text before it,
/// which is unsaved once that save lands (ahjo-yjuz).
#[gpui::test]
fn discarding_during_a_save_keeps_the_text_gone_back_to(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-discard-saving");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    let running = start(root.clone());
    let (page, cx) = with_edits(cx, &running, &["note.txt"]);
    page.update_in(cx, |p, w, cx| {
        p.save(cx);
        p.discard(w, cx);
    });
    until(cx, "the save landed", |cx| {
        page.read_with(cx, |p, _| p.opened.as_ref().unwrap().saving.is_none())
    });
    assert_eq!(std::fs::read(root.join("note.txt")).unwrap(), b"edited");
    assert_eq!(text_of(cx, &page), "before");
    page.update(cx, |p, cx| p.save(cx));
    until(cx, "saved as before", |cx| {
        page.read_with(cx, |p, _| p.drafts.is_empty())
    });
    assert_eq!(std::fs::read(root.join("note.txt")).unwrap(), b"before");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A question goes when the edit is undone to the saved text; but undone to
/// the old text while a save is on its way, the edit is unsaved once that
/// lands, so the question stays (ahjo-3cd1).
#[gpui::test]
fn a_question_goes_when_the_edit_is_undone_unless_a_save_overtakes_it(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-undone");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    let running = start(root.clone());
    let (page, cx) = with_edits(cx, &running, &["note.txt"]);
    let note = key_of(&running, &root, "note.txt");
    let undo = |cx: &mut VisualTestContext| {
        for _ in 0..10 {
            if text_of(cx, &page) != "before" {
                press(cx, "ctrl-z");
            }
        }
        assert_eq!(text_of(cx, &page), "before");
    };
    for (key, question) in [
        ("ctrl-w", "files-closing"),
        ("escape", "files-keep-editing"),
    ] {
        cx.simulate_keystrokes(key);
        until(cx, "asked", |cx| cx.debug_bounds(question).is_some());
        undo(cx);
        until(cx, "nothing asked, nothing unsaved", |cx| {
            cx.debug_bounds(question).is_none() && cx.debug_bounds("files-unsaved").is_none()
        });
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input("edited");
    }

    page.update_in(cx, |p, w, cx| {
        p.save(cx);
        p.close_tab(note.clone(), w, cx);
    });
    undo(cx);
    until(cx, "the save landed", |cx| {
        page.read_with(cx, |p, _| p.opened.as_ref().unwrap().saving.is_none())
    });
    assert_eq!(std::fs::read(root.join("note.txt")).unwrap(), b"edited");
    until(cx, "still asked, about the text undone to", |cx| {
        cx.debug_bounds("files-closing").is_some() && cx.debug_bounds("files-unsaved").is_some()
    });
    click(cx, "files-close-save");
    until(cx, "saved and closed", |cx| {
        page.read_with(cx, |p, _| p.opened.is_none())
    });
    assert_eq!(std::fs::read(root.join("note.txt")).unwrap(), b"before");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Files' list open in the panel beside the toy page; hands back the page,
/// whose the tabs are.
fn in_panel<'a>(
    cx: &'a mut TestAppContext,
    running: &Served<()>,
) -> (
    gpui::Entity<ahjo_app_shell::Shell>,
    gpui::Entity<ahjo_files_app::FilesPage>,
    &'a mut VisualTestContext,
) {
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[toy, observed_files_panel], Some(url), None, w, cx)
    });
    // Files looks at the disk only while its window is the one in use.
    cx.update(|window, _| window.activate_window());
    shell.update(cx, |s, cx| {
        s.hub()
            .update(cx, |h, cx| h.set_panel_width(480., false, cx))
    });
    until(cx, "node connected", |cx| {
        shell.read_with(cx, |s, cx| {
            !ahjo_app_kit::Host::new(s.hub()).nodes(cx).is_empty()
        })
    });
    cx.simulate_keystrokes("ctrl-shift-i");
    slid(cx);
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    (shell, page, cx)
}

/// The tabs of the panel, by what they are called.
fn panel_labels(
    shell: &gpui::Entity<ahjo_app_shell::Shell>,
    cx: &mut VisualTestContext,
) -> Vec<String> {
    cx.update(|_, cx| {
        let hub = shell.read(cx).hub().read(cx);
        let parts = hub.panel().parts().iter();
        let tabs = parts.flat_map(|p| p.tabs_on("toy").map(|t| t.label(cx).to_string()));
        tabs.collect()
    })
}

/// Clicks `name` in the panel's list, and waits for its text; hands back
/// its tab's view.
fn open_in_tab(
    cx: &mut VisualTestContext,
    page: &gpui::Entity<ahjo_files_app::FilesPage>,
    name: &str,
) -> gpui::Entity<ahjo_files_app::FilesPage> {
    let row = leak(format!("file-row-{name}"));
    if cx.debug_bounds(row).is_none() {
        cx.simulate_keystrokes("ctrl-shift-i");
    }
    tree(cx, row);
    click(cx, row);
    tree(cx, leak(format!("file-view-{name}")));
    page.read_with(cx, |p, cx| {
        let tabs = p.panel_tabs();
        let mut of = tabs.into_iter().filter(|t| {
            let shown = t.read(cx).opened.as_ref();
            shown.is_some_and(|o| o.name == name)
        });
        of.next().expect("its tab")
    })
}

/// The Files list is a tab of its own: a folder asked for as a file, and
/// what a file's tab makes in its folder, are the list's (ahjo-blmw.6).
#[gpui::test]
fn a_files_tab_leaves_folders_and_new_files_to_the_list(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-panel-folders");
    std::fs::create_dir(root.join("inner")).unwrap();
    std::fs::write(root.join("inner/deep.txt"), "deep").unwrap();
    std::fs::write(root.join("read.md"), "# Read\n\n[more](inner/deep.txt)").unwrap();
    let running = start(root.clone());
    let (shell, page, cx) = in_panel(cx, &running);
    let host = shell.read_with(cx, |s, _| {
        ahjo_app_kit::Host::new(s.hub()).for_page("toy", &[])
    });
    let ask = ahjo_app_kit::Ask::OpenPath {
        node: ahjo_core::NodeId(running.id.clone()),
        path: root.join("inner").to_string_lossy().into_owned(),
        beside: true,
    };
    cx.update(|_, cx| host.ask(ask, cx).unwrap());
    until(cx, "the list alone", |cx| {
        panel_labels(&shell, cx) == ["Files"]
    });
    tree(cx, "file-row-deep.txt");

    // A document stays when a link in it is followed.
    let read = open_in_tab(cx, &page, "read.md");
    let (node, folder) = (running.id.clone(), root.to_string_lossy().into_owned());
    read.update_in(cx, |p, window, cx| {
        p.follow_link(&node, &folder, "inner/deep.txt", window, cx)
    });
    tree(cx, "file-view-deep.txt");
    assert_eq!(panel_labels(&shell, cx), ["Files", "read.md", "deep.txt"]);

    // A find is drawn over the file.
    cx.simulate_keystrokes("ctrl-p");
    cx.run_until_parked();
    assert!(cx.debug_bounds("files-palette").is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("files-palette").is_none());
    assert!(cx.debug_bounds("file-view-deep.txt").is_some());
    // A file picked in it opens, and the find is gone.
    cx.simulate_keystrokes("ctrl-p");
    cx.simulate_input("read");
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "it is found", |cx| {
        cx.debug_bounds("hit-read.md").is_some()
    });
    cx.simulate_keystrokes("enter");
    tree(cx, "file-view-read.md");
    let finds_open = page.read_with(cx, |p, cx| {
        p.panel_tabs().iter().filter(|t| t.read(cx).palette).count()
    });
    assert_eq!(finds_open, 0);

    let deep = page.read_with(cx, |p, _| p.panel_tabs()[1].clone());
    let new_file = deep.read_with(cx, |p, _| {
        let rows = p.new_menu(p.here(root.join("inner").to_string_lossy()));
        rows.into_iter().next().expect("New file")
    });
    cx.update(|window, cx| new_file.run.clone().unwrap()(window, cx));
    cx.run_until_parked();
    tree(cx, "files-name-apply");
    cx.simulate_input("made.txt");
    cx.simulate_keystrokes("enter");
    tree(cx, "file-view-made.txt");
    assert!(root.join("inner/made.txt").exists());
}

/// A file merely clicked gives its tab to the next; one written in keeps
/// it, and asks about what is not saved when its tab closes (ahjo-blmw.6).
#[gpui::test]
fn a_clicked_file_gives_its_tab_to_the_next_until_it_is_edited(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-panel-tabs");
    for name in ["one.txt", "two.txt", "three.txt"] {
        std::fs::write(root.join(name), "before").unwrap();
    }
    let running = start(root.clone());
    let (shell, page, cx) = in_panel(cx, &running);
    for name in ["one.txt", "two.txt", "three.txt"] {
        open_in_tab(cx, &page, name);
        assert_eq!(panel_labels(&shell, cx), ["Files", name]);
    }
    let three = open_in_tab(cx, &page, "three.txt");
    begin_edit(cx, &three, "three.txt");
    open_in_tab(cx, &page, "one.txt");
    assert_eq!(panel_labels(&shell, cx), ["Files", "one.txt", "three.txt"]);
    // Closing it asks, and Cancel leaves it as it is.
    let close = leak(format!(
        "panel-tab-close-files/file/{}/{}",
        running.id,
        root.join("three.txt").display()
    ));
    click(cx, close);
    shows(cx, "files-close-save");
    cx.simulate_keystrokes("escape");
    until(cx, "nothing asked", |cx| {
        cx.debug_bounds("files-close-save").is_none()
    });
    assert_eq!(text_of(cx, &three), "edited");
    click(cx, close);
    click(cx, "files-close-save");
    until(cx, "closed, saved", |cx| {
        panel_labels(&shell, cx) == ["Files", "one.txt"]
    });
    assert_eq!(std::fs::read(root.join("three.txt")).unwrap(), b"edited");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Files another page asks for, one after another, leave one tab; the same
/// path on another device is another file, and both say where they are
/// (ahjo-blmw.6).
#[gpui::test]
fn files_opened_from_another_page_reuse_a_tab_per_device(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-panel-asked");
    for name in ["one.txt", "two.txt", "three.txt"] {
        std::fs::write(root.join(name), "before").unwrap();
    }
    let running = start(root.clone());
    let (shell, page, cx) = in_panel(cx, &running);
    let host = shell.read_with(cx, |s, _| {
        ahjo_app_kit::Host::new(s.hub()).for_page("toy", &[])
    });
    let ask = |cx: &mut VisualTestContext, node: &str, name: &str| {
        let ask = ahjo_app_kit::Ask::OpenPath {
            node: ahjo_core::NodeId(node.into()),
            path: root.join(name).to_string_lossy().into_owned(),
            beside: true,
        };
        cx.update(|_, cx| host.ask(ask, cx).unwrap());
        cx.run_until_parked();
    };
    for name in ["one.txt", "two.txt", "three.txt"] {
        ask(cx, &running.id, name);
        tree(cx, leak(format!("file-view-{name}")));
        assert_eq!(panel_labels(&shell, cx), ["Files", name]);
    }
    let three = page.read_with(cx, |p, _| p.panel_tabs()[0].clone());
    begin_edit(cx, &three, "three.txt");
    ask(cx, "elsewhere", "three.txt");
    let labels = panel_labels(&shell, cx);
    assert_eq!(labels.len(), 3, "{labels:?}");
    assert!(labels[1..].iter().all(|l| l.starts_with("three.txt on ")));
    assert_ne!(labels[1], labels[2]);
    // Its node followed no more, the file with unsaved changes stays.
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |hub, cx| {
            hub.settings.node = "http://127.0.0.1:9".into();
            hub.connect(cx);
        })
    });
    cx.run_until_parked();
    assert_eq!(panel_labels(&shell, cx).len(), 3);
    assert_eq!(text_of(cx, &three), "edited");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Of many files open in the panel, the one shown alone is looked at on
/// disk; another is read again once its tab shows (ahjo-blmw.6).
#[gpui::test]
fn only_the_file_shown_in_the_panel_follows_the_disk(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-panel-many");
    let names: Vec<String> = (0..30).map(|n| format!("{n:02}.txt")).collect();
    for name in &names {
        std::fs::write(root.join(name), "before").unwrap();
    }
    let running = start(root.clone());
    let (shell, page, cx) = in_panel(cx, &running);
    tree(cx, "file-row-00.txt");
    for name in &names {
        let key = key_of(&running, &root, name);
        let list = page.read_with(cx, |p, _| p.panel.clone().unwrap());
        list.update_in(cx, |p, w, cx| p.open_as(p.here(key.1), true, w, cx));
        cx.run_until_parked();
    }
    assert_eq!(panel_labels(&shell, cx).len(), 31);
    let tabs = page.read_with(cx, |p, _| p.panel_tabs());
    until(cx, "every one read", |cx| {
        tabs.iter().all(|t| text_of(cx, t) == "before")
    });
    for name in &names {
        std::fs::write(root.join(name), "changed on disk").unwrap();
    }
    until(cx, "the one shown", |cx| {
        cx.executor().advance_clock(Duration::from_secs(1));
        text_of(cx, &tabs[29]) == "changed on disk"
    });
    for _ in 0..5 {
        cx.executor().advance_clock(Duration::from_secs(2));
        cx.run_until_parked();
    }
    assert!(tabs[..29].iter().all(|t| text_of(cx, t) == "before"));
    let first = key_of(&running, &root, "00.txt");
    let list = page.read_with(cx, |p, _| p.panel.clone().unwrap());
    list.update_in(cx, |p, w, cx| p.open_as(p.here(first.1), true, w, cx));
    until(cx, "the first, once it shows", |cx| {
        cx.executor().advance_clock(Duration::from_secs(1));
        text_of(cx, &tabs[0]) == "changed on disk"
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Files of one name say their folders; a rename made in the list carries
/// the open file and its edit along, and a delete closes its tab
/// (ahjo-blmw.6).
#[gpui::test]
fn the_panels_open_files_follow_what_the_list_does(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-panel-follow");
    for folder in ["a", "b"] {
        std::fs::create_dir(root.join(folder)).unwrap();
        std::fs::write(root.join(folder).join("note.txt"), folder).unwrap();
    }
    let running = start(root.clone());
    let (shell, page, cx) = in_panel(cx, &running);
    tree(cx, "file-row-a");
    let list = page.read_with(cx, |p, _| p.panel.clone().unwrap());
    for folder in ["a", "b"] {
        let key = key_of(&running, &root, &format!("{folder}/note.txt"));
        list.update_in(cx, |p, w, cx| p.open_as(p.here(key.1), true, w, cx));
        cx.run_until_parked();
    }
    until(cx, "told apart", |cx| {
        panel_labels(&shell, cx) == ["Files", "a/note.txt", "b/note.txt"]
    });
    let shown = page.read_with(cx, |p, _| p.panel_tabs()[1].clone());
    begin_edit(cx, &shown, "note.txt");
    cx.simulate_keystrokes("ctrl-shift-i");
    menu_on(cx, "file-row-b");
    menu(cx, "Rename");
    shows(cx, "files-name");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("c");
    cx.simulate_keystrokes("enter");
    until(cx, "the open file followed", |cx| {
        panel_labels(&shell, cx) == ["Files", "a/note.txt", "c/note.txt"]
    });
    let moved = key_of(&running, &root, "c/note.txt");
    assert!(shown.read_with(cx, |p, _| p.drafts.contains_key(&moved)));
    menu_on(cx, "file-row-a");
    menu(cx, "Delete");
    menu(cx, "Delete");
    until(cx, "the deleted one closed, the other alone", |cx| {
        panel_labels(&shell, cx) == ["Files", "note.txt"]
    });
    // Deleted from the list, a file with an edit keeps its tab and that.
    menu_on(cx, "file-row-c");
    menu(cx, "Delete");
    menu(cx, "Delete");
    until(cx, "deleted", |_| !root.join("c").exists());
    cx.run_until_parked();
    assert_eq!(panel_labels(&shell, cx), ["Files", "note.txt"]);
    assert_eq!(text_of(cx, &shown), "edited");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A panel that was away long enough for Files to stop looking at the disk
/// looks again when it shows by a way that is not Files' own key.
#[gpui::test]
fn the_panels_file_follows_the_disk_after_it_was_out_of_sight(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-panel-out-of-sight");
    std::fs::write(root.join("one.txt"), "before").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[toy, observed_files_panel], Some(url), None, w, cx)
    });
    // Files looks only while its window is the one in use.
    cx.update(|window, _| window.activate_window());
    cx.simulate_keystrokes("ctrl-shift-i");
    slid(cx);
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    let panel = open_in_tab(cx, &page, "one.txt");
    until(cx, "the file read", |cx| text_of(cx, &panel) == "before");
    let open = |cx: &mut VisualTestContext, open: bool| {
        shell.update(cx, |s, cx| {
            s.hub().update(cx, |h, cx| h.set_panel_open(open, cx));
        });
        slid(cx);
    };
    open(cx, false);
    // Past the look that finds nobody watching.
    cx.executor().advance_clock(Duration::from_secs(5));
    cx.run_until_parked();
    std::fs::write(root.join("one.txt"), "changed meanwhile").unwrap();
    open(cx, true);
    until(cx, "the change on disk", |cx| {
        cx.executor().advance_clock(Duration::from_secs(1));
        text_of(cx, &panel) == "changed meanwhile"
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A tab that closes with its save shows the next one, and leaves the
/// keyboard in the second group's text when the user went there meanwhile
/// (ahjo-3cd1).
#[gpui::test]
fn a_tab_closed_by_its_save_leaves_the_keyboard_beside_it(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-close-beside");
    for name in ["one.txt", "two.txt", "three.txt"] {
        std::fs::write(root.join(name), "before").unwrap();
    }
    let running = start(root.clone());
    let (page, cx) = with_edits(cx, &running, &["two.txt", "one.txt"]);
    let three = key_of(&running, &root, "three.txt");
    page.update_in(cx, |p, w, cx| p.split_open(Some(three), w, cx));
    let beside = page.read_with(cx, |p, _| p.split.clone().unwrap());
    until(cx, "the file beside read", |cx| {
        text_of(cx, &beside) == "before"
    });
    let one = key_of(&running, &root, "one.txt");
    page.update_in(cx, |p, w, cx| {
        p.close_tab(one, w, cx);
        p.close_saving(true, w, cx);
        let code = beside.read(cx).code.clone();
        ahjo_app_kit::widgets::code::Code::focus(&code, w, cx);
    });
    until(cx, "closed, the next shown", |cx| {
        page.read_with(cx, |p, _| {
            p.opened.as_ref().is_some_and(|o| o.name == "two.txt") && p.tabs.open.len() == 1
        })
    });
    cx.run_until_parked();
    assert!(beside.update_in(cx, |p, w, cx| p.code.read(cx).is_focused(w)));
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A new name's box left behind the hidden side takes no Esc from the text
/// (ahjo-3cd1).
#[gpui::test]
fn escape_ends_the_edit_when_the_new_names_box_is_hidden(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-name-hidden");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    let running = start(root.clone());
    let (page, cx) = with_edits(cx, &running, &["note.txt"]);
    click(cx, "files-new");
    menu(cx, "New file");
    until(cx, "naming", |cx| cx.debug_bounds("files-name").is_some());
    click(cx, "files-side-hide");
    until(cx, "the box hidden with the side", |cx| {
        cx.debug_bounds("files-name").is_none()
    });
    page.update_in(cx, |p, w, cx| {
        ahjo_app_kit::widgets::code::Code::focus(&p.code, w, cx)
    });
    cx.simulate_keystrokes("escape");
    until(cx, "asked about the edit", |cx| {
        cx.debug_bounds("files-keep-editing").is_some()
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Deleting takes the unsaved edits under it along, so its row says so
/// before it is picked, and only then (ahjo-55xq).
#[gpui::test]
fn delete_says_which_unsaved_edits_go_with_it(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-delete-unsaved");
    std::fs::create_dir(root.join("junk")).unwrap();
    std::fs::write(root.join("junk/one.txt"), "one").unwrap();
    std::fs::write(root.join("two.txt"), "two").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    tree(cx, "file-row-junk");
    click(cx, "file-row-junk");
    until(cx, "the folder open", |cx| {
        cx.debug_bounds("file-row-one.txt").is_some()
    });
    click(cx, "file-row-one.txt");
    until(cx, "viewer", |cx| cx.debug_bounds("files-edit").is_some());
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("not saved");
    until(cx, "unsaved", |cx| {
        cx.debug_bounds("files-unsaved").is_some()
    });
    menu_on(cx, "file-row-two.txt");
    until(cx, "a menu with nothing to lose", |cx| {
        cx.debug_bounds("menu-label-Delete").is_some()
    });
    assert!(cx.debug_bounds("menu-hint-Delete").is_none());
    cx.simulate_keystrokes("escape");
    until(cx, "the menu closed", |cx| {
        cx.debug_bounds("menu-label-Delete").is_none()
    });
    menu_on(cx, "file-row-junk");
    until(cx, "the folder's menu names the loss", |cx| {
        cx.debug_bounds("menu-hint-Delete").is_some()
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// The question before a tab closes shows over that tab's file only, so
/// its Save cannot save another; and discarding an edit that met another's
/// takes the offers to save it along (ahjo-2aoy).
#[gpui::test]
fn a_question_about_an_edit_goes_where_the_edit_goes(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-question-place");
    std::fs::write(root.join("one.txt"), "one").unwrap();
    std::fs::write(root.join("two.txt"), "two").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    tree(cx, "file-row-one.txt");
    for name in ["two", "one"] {
        click(cx, &format!("file-row-{name}.txt"));
        until(cx, "shown to read", |cx| {
            cx.debug_bounds(if name == "one" {
                "file-view-one.txt"
            } else {
                "file-view-two.txt"
            })
            .is_some()
                && cx.debug_bounds("files-edit").is_some()
        });
        click(cx, "files-edit");
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input("edited");
        until(cx, "unsaved", |cx| {
            cx.debug_bounds("files-unsaved").is_some()
        });
    }
    cx.simulate_keystrokes("ctrl-w");
    until(cx, "asked before closing", |cx| {
        cx.debug_bounds("files-closing").is_some()
    });
    // Discarding the edit leaves nothing to ask.
    click(cx, "files-discard");
    until(cx, "discarded, nothing asked", |cx| {
        cx.debug_bounds("files-edit").is_some() && cx.debug_bounds("files-closing").is_none()
    });
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("edited");
    until(cx, "unsaved, not asked about again", |cx| {
        cx.debug_bounds("files-unsaved").is_some() && cx.debug_bounds("files-closing").is_none()
    });
    cx.simulate_keystrokes("ctrl-w");
    until(cx, "asked once more", |cx| {
        cx.debug_bounds("files-closing").is_some()
    });
    click(cx, "files-tab-two.txt");
    until(cx, "the other file, not asked about", |cx| {
        cx.debug_bounds("file-view-two.txt").is_some() && cx.debug_bounds("files-closing").is_none()
    });
    click(cx, "files-tab-one.txt");
    until(cx, "asked over its own file", |cx| {
        cx.debug_bounds("files-closing").is_some()
    });
    click(cx, "files-close-save");
    until(cx, "saved and closed", |cx| {
        std::fs::read(root.join("one.txt")).unwrap() == b"edited"
            && cx.debug_bounds("files-tab-one.txt").is_none()
    });
    assert_eq!(std::fs::read(root.join("two.txt")).unwrap(), b"two");

    // The page goes on to the tab left, as it does for Don't save.
    until(cx, "the other edit shown", |cx| {
        cx.debug_bounds("file-view-two.txt").is_some() && cx.debug_bounds("files-discard").is_some()
    });
    std::fs::write(root.join("two.txt"), "theirs").unwrap();
    click(cx, "files-save");
    until(cx, "conflict", |cx| {
        cx.debug_bounds("conflict-copy").is_some()
    });
    click(cx, "files-discard");
    until(cx, "theirs to read, nothing offered", |cx| {
        cx.debug_bounds("files-edit").is_some() && cx.debug_bounds("conflict-copy").is_none()
    });
    assert_eq!(std::fs::read(root.join("two.txt")).unwrap(), b"theirs");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Ctrl+S saves with the keyboard in the replace field, and it stays there
/// (ahjo-z0f7).
#[gpui::test]
fn ctrl_s_saves_from_the_replace_field(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-save-from-replace");
    std::fs::write(root.join("note.txt"), "one tide, two tide").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    tree(cx, "file-row-note.txt");
    click(cx, "file-row-note.txt");
    until(cx, "viewer", |cx| cx.debug_bounds("files-edit").is_some());
    cx.simulate_keystrokes("ctrl-h");
    cx.simulate_input("tide");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("wave");
    click(cx, "files-replace-all");
    until(cx, "replaced", |cx| {
        cx.debug_bounds("files-unsaved").is_some()
    });
    page.update_in(cx, |p, w, cx| {
        ahjo_app_kit::widgets::field::focus(&p.infile_with, w, cx)
    });
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "saved", |_| {
        std::fs::read(root.join("note.txt")).ok().as_deref() == Some(b"one wave, two wave")
    });
    assert!(page.update_in(cx, |p, w, cx| p.infile_with.read(cx).is_focused(w)));
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// The box for a new file's name, left by a click elsewhere, goes away
/// with Esc, and a find takes its place (ahjo-suep).
#[gpui::test]
fn a_new_name_left_behind_gives_the_find_its_place_back(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-name-left");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    tree(cx, "file-row-note.txt");
    click(cx, "file-row-note.txt");
    until(cx, "viewer", |cx| cx.debug_bounds("files-edit").is_some());
    let naming = |cx: &mut VisualTestContext| cx.debug_bounds("files-name").is_some();
    for (place, key) in [
        ("the list", "escape"),
        ("the text", "escape"),
        ("the text", "ctrl-p"),
    ] {
        click(cx, "files-new");
        menu(cx, "New file");
        cx.simulate_input("left.txt");
        until(cx, "naming", naming);
        page.update_in(cx, |p, w, cx| match place {
            "the list" => w.focus(&p.focus, cx),
            _ => ahjo_app_kit::widgets::code::Code::focus(&p.code, w, cx),
        });
        cx.simulate_keystrokes(key);
        until(cx, "the find in its place", |cx| {
            !naming(cx) && cx.debug_bounds("files-search").is_some()
        });
    }
    cx.simulate_input("note");
    assert_eq!(
        page.read_with(cx, |p, cx| p.query.read(cx).text.clone()),
        "note"
    );
    assert!(!root.join("left.txt").exists());
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// The keyboard is where the work is: in the text after a look at another
/// page, in a name that was refused, and in a file just made.
#[gpui::test]
fn the_keyboard_stays_with_the_text_and_the_name_being_written(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-keyboard");
    std::fs::write(root.join("note.txt"), "").unwrap();
    std::fs::write(root.join("taken.txt"), "").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files, toy], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    let text =
        |cx: &mut VisualTestContext| page.read_with(cx, |p, cx| p.code.read(cx).text().to_owned());
    // A field hears that the keyboard left it only in the window in use.
    cx.update(|window, _| window.activate_window());
    tree(cx, "file-row-note.txt");
    click(cx, "file-row-note.txt");
    until(cx, "viewer", |cx| cx.debug_bounds("files-edit").is_some());
    click(cx, "files-edit");
    cx.simulate_input("one");
    for id in ["toy", "files"] {
        shell.update_in(cx, |s, window, cx| s.show_id(id, window, cx));
        cx.run_until_parked();
    }
    cx.simulate_input("two");
    assert_eq!(text(cx), "onetwo", "typing goes on after another page");
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "saved", |_| {
        std::fs::read(root.join("note.txt")).unwrap() == b"onetwo"
    });

    click(cx, "files-new");
    menu(cx, "New file");
    until(cx, "naming", |cx| cx.debug_bounds("files-name").is_some());
    cx.simulate_input("taken.txt");
    let before = said_at(&shell, cx);
    cx.simulate_keystrokes("enter");
    until(cx, "refused", |cx| said_at(&shell, cx) != before);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("made.txt");
    cx.simulate_keystrokes("enter");
    until(cx, "the file made, open to be written", |cx| {
        page.read_with(cx, |p, _| {
            p.opened
                .as_ref()
                .is_some_and(|o| o.name == "made.txt" && o.editing)
        })
    });
    cx.simulate_input("words");
    assert_eq!(text(cx), "words");
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "written", |_| {
        std::fs::read(root.join("made.txt")).unwrap() == b"words"
    });

    menu_on(cx, "file-row-note.txt");
    menu(cx, "Rename");
    until(cx, "renaming", |cx| cx.debug_bounds("files-name").is_some());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("taken.txt");
    let before = said_at(&shell, cx);
    cx.simulate_keystrokes("enter");
    until(cx, "refused", |cx| said_at(&shell, cx) != before);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("other.txt");
    cx.simulate_keystrokes("enter");
    until(cx, "renamed after the refusal", |_| {
        root.join("other.txt").is_file()
    });

    // Refused after a click into the text: the keyboard stays there.
    let written = text(cx);
    tree(cx, "file-row-other.txt");
    menu_on(cx, "file-row-other.txt");
    menu(cx, "Rename");
    until(cx, "renaming", |cx| cx.debug_bounds("files-name").is_some());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("taken.txt");
    let before = said_at(&shell, cx);
    page.update_in(cx, |p, w, cx| {
        ahjo_app_kit::widgets::code::Code::focus(&p.code, w, cx)
    });
    until(cx, "refused again", |cx| said_at(&shell, cx) != before);
    page.update_in(cx, |p, w, cx| {
        assert!(gpui::Focusable::focus_handle(&p.code, cx).is_focused(w));
    });
    assert_eq!(text(cx), written);
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Edit left with Escape, and a tab opened again and closed, leave the
/// page's keys working: Ctrl+P still reaches the find.
#[gpui::test]
fn the_find_is_a_key_away_after_an_edit_or_a_tab_ends(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-keys-live");
    std::fs::write(root.join("page.md"), "# Page\n").unwrap();
    std::fs::write(root.join("note.txt"), "note").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    let find_works = |cx: &mut VisualTestContext, words: &str| {
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-p ctrl-a");
        cx.simulate_input(words);
        assert_eq!(
            page.read_with(cx, |p, cx| p.query.read(cx).text.clone()),
            words
        );
        page.update_in(cx, |p, w, cx| w.focus(&p.focus, cx));
        cx.run_until_parked();
    };
    let open = |cx: &mut VisualTestContext, name: &str| {
        let path = root.join(name).to_string_lossy().into_owned();
        page.update_in(cx, |p, w, cx| p.open(p.here(path), w, cx));
        let name = name.to_owned();
        until(cx, "open", |cx| {
            cx.debug_bounds("files-edit").is_some()
                && page.read_with(cx, |p, _| p.opened.as_ref().is_some_and(|o| o.name == name))
        });
    };
    tree(cx, "file-row-page.md");
    open(cx, "page.md");
    click(cx, "files-edit");
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    find_works(cx, "after");
    open(cx, "note.txt");
    page.update_in(cx, |p, w, cx| {
        ahjo_app_kit::widgets::code::Code::focus(&p.code, w, cx)
    });
    for key in ["ctrl-w", "ctrl-shift-t", "ctrl-w"] {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
    }
    find_works(cx, "again");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A save answered after another file was opened still lands on its own
/// tab: coming back finds it saved, and the next save is not a conflict
/// with the app's own write.
#[gpui::test]
fn a_save_answered_after_switching_files_lands_on_its_tab(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-save-away");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    std::fs::write(root.join("other.txt"), "other").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    tree(cx, "file-row-note.txt");
    click(cx, "file-row-note.txt");
    until(cx, "viewer", |cx| cx.debug_bounds("files-edit").is_some());
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("first");
    let other = root.join("other.txt").to_string_lossy().into_owned();
    // Saved and left in one step, so the answer can only come after.
    page.update_in(cx, |p, w, cx| {
        p.save(cx);
        p.open(p.here(other), w, cx);
    });
    until(cx, "first saved", |_| {
        std::fs::read(root.join("note.txt")).ok().as_deref() == Some(b"first")
    });
    let note = (
        running.id.clone(),
        root.join("note.txt").to_string_lossy().into_owned(),
    );
    until(cx, "the draft acknowledged", |cx| {
        page.read_with(cx, |p, _| !p.drafts.contains_key(&note))
    });
    click(cx, "file-row-note.txt");
    until(cx, "note shown again", |cx| {
        cx.debug_bounds("file-view-note.txt").is_some()
    });
    assert!(cx.debug_bounds("files-unsaved").is_none());
    if cx.debug_bounds("files-save").is_none() {
        click(cx, "files-edit");
    }
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("second");
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "second saved", |_| {
        std::fs::read(root.join("note.txt")).ok().as_deref() == Some(b"second")
    });
    assert!(cx.debug_bounds("conflict-copy").is_none());
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A file opened from a find is the folders' row when the find ends, not
/// the row the find began on.
#[gpui::test]
fn the_folders_come_back_on_the_file_a_find_opened(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-find-row");
    std::fs::write(root.join("first.txt"), "first").unwrap();
    std::fs::write(root.join("second.txt"), "second").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    tree(cx, "file-row-first.txt");
    click(cx, "file-row-first.txt");
    until(cx, "first open", |cx| {
        cx.debug_bounds("file-view-first.txt").is_some()
    });
    click(cx, "files-search");
    cx.simulate_input("second");
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "a name found", |cx| {
        cx.debug_bounds("hit-second.txt").is_some()
    });
    cx.simulate_keystrokes("enter");
    until(cx, "second open", |cx| {
        cx.debug_bounds("file-view-second.txt").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "the row of the file open", |cx| {
        cx.debug_bounds("picked-second.txt").is_some()
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Files over [`a_folder_to_find_in`], its newest file open.
fn with_a_find<'a>(
    cx: &'a mut TestAppContext,
    running: &Served<()>,
) -> (
    gpui::Entity<ahjo_files_app::FilesPage>,
    &'a mut VisualTestContext,
) {
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    until(cx, "the newest file and the folders", |cx| {
        cx.debug_bounds("file-view-plan.md").is_some()
            && cx.debug_bounds("file-row-loose.txt").is_some()
    });
    (page, cx)
}
fn a_folder_to_find_in(name: &str) -> std::path::PathBuf {
    let root = ahjo_testkit::fresh_dir(name);
    std::fs::create_dir(root.join("proj")).unwrap();
    for (name, text, ago) in [
        ("proj/plan.md", "What the plan is.\n", 10),
        ("loose.txt", "loose", 20),
    ] {
        std::fs::write(root.join(name), text).unwrap();
        modified(&root.join(name), ago);
    }
    root
}
fn find_plan(cx: &mut VisualTestContext) {
    click(cx, "files-search");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("plan");
    cx.executor().advance_clock(Duration::from_millis(300));
    shows(cx, "hit-plan.md");
}

/// Changes pressed over a find shows what changed (ahjo-swo2).
#[gpui::test]
fn changes_pressed_over_a_find_shows_its_list_until_the_words_are_edited(cx: &mut TestAppContext) {
    a_tab_over_a_find(cx, "files-side-changes", "group-proj");
}

/// Folders pressed over a find shows the folders (ahjo-swo2).
#[gpui::test]
fn folders_pressed_over_a_find_shows_its_list_until_the_words_are_edited(cx: &mut TestAppContext) {
    a_tab_over_a_find(cx, "files-side-folders", "file-row-loose.txt");
}

/// `tab` pressed over a find shows its list, which holds `row`, the words
/// kept in the field; the keyboard steps through the list shown, and an edit
/// of the words finds again.
fn a_tab_over_a_find(cx: &mut TestAppContext, tab: &'static str, row: &'static str) {
    let root = a_folder_to_find_in(&format!("{tab}-over-find"));
    let running = start(root.clone());
    let (page, cx) = with_a_find(cx, &running);
    let words =
        |cx: &mut VisualTestContext| page.read_with(cx, |p, cx| p.query.read(cx).text.clone());
    // From the other tab, then with the tab already chosen.
    let other = match tab {
        "files-side-folders" => "files-side-changes",
        _ => "files-side-folders",
    };
    click(cx, other);
    for _ in 0..2 {
        find_plan(cx);
        assert!(cx.debug_bounds(row).is_none(), "the find's results show");
        click(cx, tab);
        until(cx, "the tab's own list", |cx| {
            cx.debug_bounds(row).is_some() && cx.debug_bounds("hit-plan.md").is_none()
        });
        assert_eq!(words(cx), "plan");
        cx.simulate_keystrokes("home down");
        page.read_with(cx, |p, _| assert_eq!(p.pick.as_ref(), p.picks().get(1)));
        cx.simulate_keystrokes("ctrl-p end");
        cx.simulate_input(".md");
        cx.executor().advance_clock(Duration::from_millis(300));
        shows(cx, "hit-plan.md");
        assert_eq!(words(cx), "plan.md");
        assert!(cx.debug_bounds(row).is_none(), "the results again");
        // Pressed before the find has asked, it is never answered.
        cx.simulate_input("x");
        click(cx, tab);
        cx.executor().advance_clock(Duration::from_millis(300));
        shows(cx, row);
        page.read_with(cx, |p, _| assert!(p.find.is_none()));
    }
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// With a find's words set aside the keys go on: Esc in the field leaves the
/// list on its row, Ctrl+Shift+F looks for the words inside the files, and
/// Ctrl+Shift+E shows the folders as pressing Folders does (ahjo-swo2).
#[gpui::test]
fn the_keys_go_on_after_a_find_is_set_aside(cx: &mut TestAppContext) {
    let root = a_folder_to_find_in("files-find-aside-keys");
    let running = start(root.clone());
    let (page, cx) = with_a_find(cx, &running);
    let words =
        |cx: &mut VisualTestContext| page.read_with(cx, |p, cx| p.query.read(cx).text.clone());
    cx.simulate_keystrokes("ctrl-w");
    until(cx, "nothing open", |cx| {
        cx.debug_bounds("file-view-plan.md").is_none()
    });
    page.update_in(cx, |p, w, cx| w.focus(&p.focus, cx));
    cx.simulate_keystrokes("home down");
    let picked = page.read_with(cx, |p, _| p.pick.clone());
    assert!(picked.is_some());
    find_plan(cx);
    click(cx, "files-side-folders");
    shows(cx, "file-row-loose.txt");
    assert_eq!(page.read_with(cx, |p, _| p.pick.clone()), picked);
    click(cx, "files-search");
    cx.simulate_keystrokes("escape");
    assert_eq!(words(cx), "");
    assert_eq!(page.read_with(cx, |p, _| p.pick.clone()), picked);

    find_plan(cx);
    click(cx, "files-side-folders");
    shows(cx, "file-row-loose.txt");
    cx.simulate_keystrokes("ctrl-shift-f");
    cx.executor().advance_clock(Duration::from_millis(300));
    shows(cx, "hit-file-plan.md");
    assert_eq!(words(cx), "plan");

    cx.simulate_keystrokes("ctrl-shift-e");
    until(cx, "the folders", |cx| {
        cx.debug_bounds("file-row-loose.txt").is_some()
            && cx.debug_bounds("hit-file-plan.md").is_none()
    });
    assert_eq!(words(cx), "plan");
    cx.simulate_keystrokes("home down");
    page.read_with(cx, |p, _| assert_eq!(p.pick.as_ref(), p.picks().get(1)));
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Unsaved edits in the main Files page hold the app window open.
#[gpui::test]
fn unsaved_file_holds_the_window_until_the_user_decides(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-close");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    tree(cx, "file-row-note.txt");
    click(cx, "file-row-note.txt");
    until(cx, "viewer", |cx| cx.debug_bounds("files-edit").is_some());
    click(cx, "files-edit");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("unsaved");
    assert!(!cx.simulate_close(), "the unsaved draft refuses close");
    until(cx, "close confirmation", |cx| {
        cx.debug_bounds("close-stay").is_some()
    });
    click(cx, "close-stay");
    assert!(!cx.simulate_close(), "keeping the edit still refuses close");
    assert_eq!(std::fs::read(root.join("note.txt")).unwrap(), b"before");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Markdown reads rendered and JSON laid out, while editing either uses
/// the file's own text; binary offers a download; a refusal says why.
#[cfg(unix)]
#[gpui::test]
fn read_markdown_json_text_binary_and_permission_error(cx: &mut TestAppContext) {
    use ahjo_app_kit::widgets::code::Mark;
    use ahjo_files_app::open::Show;
    use std::os::unix::fs::PermissionsExt;
    let root = ahjo_testkit::fresh_dir("files-read-finish");
    let downloads = ahjo_testkit::fresh_dir("files-read-downloads");
    std::fs::write(root.join("README.md"), "# Heading\nBody\n").unwrap();
    std::fs::write(root.join("data.json"), "{\"a\":1}").unwrap();
    std::fs::write(root.join("lines.txt"), "first\nsecond\n").unwrap();
    std::fs::write(root.join("data.bin"), [0, 255, 32]).unwrap();
    std::fs::write(root.join("secret.txt"), "secret").unwrap();
    std::fs::set_permissions(
        root.join("secret.txt"),
        std::fs::Permissions::from_mode(0o000),
    )
    .unwrap();
    let settings = root.join("settings.json");
    std::fs::write(
        &settings,
        serde_json::to_vec(&serde_json::json!({"files":{"download_folder":downloads}})).unwrap(),
    )
    .unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), Some(settings), w, cx)
    });
    tree(cx, "file-row-README.md");
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    click(cx, "file-row-README.md");
    until(cx, "rendered markdown", |cx| {
        cx.debug_bounds("files-markdown-rendered").is_some()
            && page.read_with(cx, |p, _| {
                p.opened.as_ref().is_some_and(|o| {
                    matches!(
                        o.show,
                        Show::Text {
                            markdown: Some(_),
                            ..
                        }
                    )
                })
            })
    });
    // What changed is marked on its blocks by the lines they had when the
    // text was read: a draw does not read it again.
    page.update(cx, |p, _| {
        let o = p.opened.as_mut().unwrap();
        o.changes = Some(ahjo_files_app::store::marks::Changes {
            marks: vec![(1, Mark::New)],
            ..Default::default()
        });
        let text = std::mem::take(&mut o.saved);
        assert_eq!(p.block_marks(), [None, Some(Mark::New)]);
        let o = p.opened.as_mut().unwrap();
        (o.saved, o.changes) = (text, None);
    });
    click(cx, "files-edit");
    until(cx, "its source to edit", |cx| {
        cx.debug_bounds("files-markdown-rendered").is_none()
            && cx.debug_bounds("files-code-top-1").is_some()
    });
    cx.simulate_keystrokes("escape");
    click(cx, "file-row-data.json");
    until(cx, "JSON laid out", |cx| {
        cx.debug_bounds("files-json-formatted").is_some()
    });
    assert_eq!(
        page.read_with(cx, |p, cx| p.pretty_code.read(cx).text().to_owned()),
        "{\n  \"a\": 1\n}"
    );
    click(cx, "files-edit");
    assert_eq!(
        page.read_with(cx, |p, cx| p.code.read(cx).text().to_owned()),
        "{\"a\":1}"
    );
    assert!(cx.debug_bounds("files-json-formatted").is_none());
    cx.simulate_keystrokes("escape");
    click(cx, "file-row-lines.txt");
    until(cx, "text view", |cx| {
        page.read_with(cx, |p, cx| {
            p.opened
                .as_ref()
                .is_some_and(|o| o.name == "lines.txt" && matches!(o.show, Show::Text { .. }))
                && p.code.read(cx).text() == "first\nsecond\n"
        })
    });
    click(cx, "file-row-data.bin");
    until(cx, "binary download", |cx| {
        cx.debug_bounds("viewer-download").is_some()
    });
    click(cx, "viewer-download");
    let destination = downloads.join("data.bin");
    let notice = format!("Downloaded to {}", destination.display());
    until(cx, "binary downloaded", |cx| {
        std::fs::read(&destination).ok().as_deref() == Some(&[0, 255, 32])
            && status(&shell, cx) == notice
    });
    click(cx, "file-row-secret.txt");
    until(cx, "permission denied", |cx| {
        cx.debug_bounds("files-failed").is_some()
            && page.read_with(cx, |p, _| p.opened.as_ref().is_some_and(|o| matches!(&o.show, Show::Failed(message) if message.contains("Permission denied"))))
    });
    drop(running);
    std::fs::set_permissions(
        root.join("secret.txt"),
        std::fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    std::fs::remove_dir_all(root).unwrap();
    std::fs::remove_dir_all(downloads).unwrap();
}

/// Changes is offered only for a file its repository says changed; new
/// files, folders, a rename and a delete go through the menus.
#[gpui::test]
fn create_rename_delete_and_diff_in_the_files_page(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-act-finish");
    let git = |args: &[&str]| {
        let output = ahjo_testkit::git()
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q"]);
    std::fs::write(root.join("tracked.txt"), "before\n").unwrap();
    std::fs::write(root.join("clean.txt"), "unchanged\n").unwrap();
    git(&["add", "tracked.txt", "clean.txt"]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-qm",
        "initial",
    ]);
    std::fs::write(root.join("tracked.txt"), "after\n").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    tree(cx, "file-row-tracked.txt");
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    click(cx, "file-row-clean.txt");
    until(cx, "a clean file read", |cx| {
        cx.debug_bounds("files-edit").is_some()
            && page.read_with(cx, |p, _| {
                p.opened.as_ref().is_some_and(|o| o.name == "clean.txt")
            })
    });
    click(cx, "file-row-tracked.txt");
    until(cx, "Changes offered", |cx| {
        cx.debug_bounds("files-changes").is_some()
    });
    click(cx, "file-row-clean.txt");
    until(cx, "a clean file read again", |cx| {
        cx.debug_bounds("file-view-clean.txt").is_some() && cx.debug_bounds("files-edit").is_some()
    });
    assert!(
        cx.debug_bounds("files-changes").is_none(),
        "nothing to show"
    );
    click(cx, "file-row-tracked.txt");
    until(cx, "Changes offered again", |cx| {
        cx.debug_bounds("files-changes").is_some()
    });
    click(cx, "files-changes");
    until(cx, "diff against HEAD", |cx| {
        (cx.debug_bounds("files-diff-inline").is_some()
            || cx.debug_bounds("files-diff-sides").is_some())
            && page.read_with(cx, |p, _| {
                p.opened
                    .as_ref()
                    .and_then(|o| o.diff.as_ref())
                    .is_some_and(|d| d.diff.contains("-before\n+after"))
            })
    });
    menu_on(cx, "file-row-tracked.txt");
    menu(cx, "Rename");
    // Renamed in its row, where its name was; the find stays in the head.
    until(cx, "the name's field", |cx| {
        cx.debug_bounds("files-name").is_some()
    });
    let field = cx.debug_bounds("files-name").unwrap();
    let row = cx.debug_bounds("file-row-tracked.txt").unwrap();
    assert!(
        row.contains(&field.center()),
        "{field:?} in its row {row:?}"
    );
    assert!(cx.debug_bounds("files-search").is_some(), "the find stays");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("renamed.txt");
    cx.simulate_keystrokes("enter");
    until(cx, "open file follows rename", |cx| {
        root.join("renamed.txt").is_file()
            && cx.debug_bounds("file-view-renamed.txt").is_some()
            && cx.debug_bounds("file-row-renamed.txt").is_some()
            && cx.debug_bounds("file-row-tracked.txt").is_none()
            && cx.debug_bounds("files-name").is_none()
    });
    // From the viewer's "…", the open file's name is edited over it; Esc
    // keeps it, and a click elsewhere renames it as Enter does.
    click(cx, "files-more");
    until(cx, "file menu", |cx| {
        cx.debug_bounds("menu-label-Rename").is_some()
    });
    menu(cx, "Rename");
    until(cx, "the name's field", |cx| {
        cx.debug_bounds("files-name").is_some()
    });
    let field = cx.debug_bounds("files-name").unwrap();
    let viewer = cx.debug_bounds("file-view-renamed.txt").unwrap();
    assert!(
        viewer.contains(&field.center()),
        "{field:?} over the viewer {viewer:?}"
    );
    cx.simulate_input("dropped.txt");
    cx.simulate_keystrokes("escape");
    until(cx, "rename let go", |cx| {
        cx.debug_bounds("files-name").is_none()
    });
    cx.run_until_parked();
    assert!(root.join("renamed.txt").is_file());
    assert!(!root.join("dropped.txt").exists());
    click(cx, "files-more");
    until(cx, "file menu", |cx| {
        cx.debug_bounds("menu-label-Rename").is_some()
    });
    menu(cx, "Rename");
    until(cx, "the name's field", |cx| {
        cx.debug_bounds("files-name").is_some()
    });
    cx.simulate_input("clicked.txt");
    // Focus leaving a field is seen only in an active window, drawn
    // active with the field focused.
    cx.update(|window, _| window.activate_window());
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let away = cx.debug_bounds("files-search").unwrap().center();
    cx.simulate_click(away, Modifiers::none());
    until(cx, "a click elsewhere renames it", |cx| {
        root.join("clicked.txt").is_file()
            && cx.debug_bounds("file-view-clicked.txt").is_some()
            && cx.debug_bounds("files-name").is_none()
    });
    click(cx, "files-new");
    menu(cx, "New file");
    cx.simulate_input("new.txt");
    cx.simulate_keystrokes("enter");
    until(cx, "new file, open to write", |cx| {
        root.join("new.txt").is_file()
            && cx.debug_bounds("file-row-new.txt").is_some()
            && cx.debug_bounds("file-view-new.txt").is_some()
    });
    click(cx, "files-new");
    menu(cx, "New folder");
    cx.simulate_input("new-folder");
    click(cx, "files-name-apply");
    until(cx, "new folder", |cx| {
        root.join("new-folder").is_dir() && cx.debug_bounds("file-row-new-folder").is_some()
    });
    click(cx, "files-new");
    menu(cx, "New file");
    cx.simulate_input("abandoned.txt");
    cx.simulate_keystrokes("escape");
    until(cx, "naming cancelled", |cx| {
        cx.debug_bounds("files-name").is_none()
    });
    assert!(!root.join("abandoned.txt").exists());
    menu_on(cx, "file-row-new.txt");
    menu(cx, "Delete");
    assert!(root.join("new.txt").exists());
    menu(cx, "Delete");
    until(cx, "delete confirmed in the list and viewer", |cx| {
        !root.join("new.txt").exists()
            && cx.debug_bounds("file-row-new.txt").is_none()
            && cx.debug_bounds("file-view-new.txt").is_none()
            && page.read_with(cx, |p, _| p.opened.is_none())
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui::test]
fn picture_zoom_can_switch_between_fit_and_actual_size(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-picture");
    std::fs::write(root.join("pixel.png"), include_bytes!("pixel.png")).unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    tree(cx, "file-row-pixel.png");
    click(cx, "file-row-pixel.png");
    until(cx, "zoom controls", |cx| {
        cx.debug_bounds("zoom-1").is_some()
    });
    click(cx, "zoom-1");
    assert_eq!(kept(&shell, cx).zoom, Some(100));
    click(cx, "zoom-fit");
    assert_eq!(kept(&shell, cx).zoom, None);
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui::test]
fn media_layer_returns_to_selection_and_pop_out_keeps_the_file(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-pop-out");
    std::fs::write(root.join("pixel.png"), include_bytes!("pixel.png")).unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    tree(cx, "file-row-pixel.png");
    click(cx, "file-row-pixel.png");
    until(cx, "zoom controls", |cx| {
        cx.debug_bounds("zoom-1").is_some()
    });
    let position = cx.debug_bounds("media-preview").unwrap().center();
    let modifiers = Modifiers::none();
    let button = gpui::MouseButton::Left;
    let expand = |cx: &mut VisualTestContext| {
        cx.simulate_event(gpui::MouseDownEvent {
            position,
            modifiers,
            button,
            click_count: 2,
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position,
            modifiers,
            button,
            click_count: 2,
        });
        tree(cx, "media-view-pixel.png");
    };
    expand(cx);
    cx.simulate_keystrokes("escape");
    until(cx, "back at the same picture", |cx| {
        cx.debug_bounds("media-view-pixel.png").is_none()
            && cx.debug_bounds("file-view-pixel.png").is_some()
    });
    assert!(
        kept(&shell, cx)
            .tree
            .selected
            .unwrap()
            .ends_with("pixel.png")
    );
    // Rename in the full view closes it: the name is typed under it.
    expand(cx);
    let middle = cx.debug_bounds("media-view-pixel.png").unwrap().center();
    cx.simulate_mouse_down(middle, gpui::MouseButton::Right, modifiers);
    tree(cx, "menu-label-Rename");
    menu(cx, "Rename");
    until(cx, "the name to type, in the viewer's head", |cx| {
        cx.debug_bounds("media-view-pixel.png").is_none() && cx.debug_bounds("files-name").is_some()
    });
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("dot.png");
    cx.simulate_keystrokes("enter");
    until(cx, "renamed", |cx| {
        root.join("dot.png").is_file() && cx.debug_bounds("file-view-dot.png").is_some()
    });
    until(cx, "the picture again", |cx| {
        cx.debug_bounds("media-preview").is_some()
    });
    cx.simulate_mouse_down(position, gpui::MouseButton::Right, modifiers);
    tree(cx, "menu-label-Pop out");
    click(cx, "menu-label-Pop out");
    until(cx, "second window", |cx| cx.windows().len() == 2);
    let main = gpui::VisualContext::window_handle(&*cx);
    let pop = cx.windows().into_iter().find(|w| *w != main).unwrap();
    let mut pop = VisualTestContext::from_window(pop, cx);
    tree(&mut pop, "media-view-dot.png");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A moving picture moves: while it is shown the window is asked for its
/// next frame, which a still one never needs.
#[gpui::test]
fn a_moving_picture_asks_for_its_next_frame(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-moving");
    std::fs::write(root.join("pixel.png"), include_bytes!("pixel.png")).unwrap();
    std::fs::write(
        root.join("two-frames.gif"),
        include_bytes!("two-frames.gif"),
    )
    .unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    // The frames asked for on each of a few draws once the picture is
    // shown, after one draw for what was asked before and with the page's
    // own motion (a tab's mark drawing out) over: the test clock moves only
    // when told.
    let asked = |cx: &mut VisualTestContext| {
        let mut draw = || {
            cx.executor().advance_clock(Duration::from_secs(1));
            cx.run_until_parked();
            cx.update(|window, cx| {
                let n = window.simulate_next_frame(cx);
                window.refresh();
                n
            })
        };
        draw();
        (0..3).map(|_| draw()).collect::<Vec<usize>>()
    };
    // A picture moves only in the window in use.
    cx.update(|window, _| window.activate_window());
    tree(cx, "file-row-pixel.png");
    click(cx, "file-row-pixel.png");
    until(cx, "the still picture", |cx| {
        cx.debug_bounds("files-picture").is_some()
    });
    assert_eq!(asked(cx), [0, 0, 0], "a still picture asks for no frames");
    click(cx, "file-row-two-frames.gif");
    until(cx, "the moving picture", |cx| {
        cx.debug_bounds("file-view-two-frames.gif").is_some()
            && cx.debug_bounds("files-picture").is_some()
    });
    let moving = asked(cx);
    assert!(
        moving.iter().all(|&n| n > 0),
        "a moving picture asks for each next frame: {moving:?}"
    );
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui::test]
fn arrows_and_buttons_browse_media_in_folder_order(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-media-step");
    std::fs::write(root.join("pixel.png"), include_bytes!("pixel.png")).unwrap();
    std::fs::write(root.join("q.txt"), "notes").unwrap();
    std::fs::write(root.join("z.glb"), []).unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    tree(cx, "file-row-pixel.png");
    click(cx, "file-row-pixel.png");
    until(cx, "zoom controls", |cx| {
        cx.debug_bounds("zoom-1").is_some()
    });
    cx.simulate_keystrokes("right");
    until(cx, "model after image", |cx| {
        cx.debug_bounds("file-view-z.glb").is_some()
    });
    click(cx, "media-prev");
    until(cx, "previous image", |cx| {
        cx.debug_bounds("file-view-pixel.png").is_some()
    });
    assert!(cx.debug_bounds("media-prev").is_none());
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// The side shows the folders or what changed by where, and is kept;
/// Changes opens a group as a place; Ctrl+B hides the side, the find
/// opening over the files, and shows it again as it was.
#[gpui::test]
fn the_side_switches_views_and_hides(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-side");
    std::fs::create_dir_all(root.join("proj/docs")).unwrap();
    for (name, text, ago) in [
        ("proj/README.md", "# Proj\n\nWhat it is.\n", 50),
        ("proj/docs/plan.md", "---\nkind: plan\n---\n# Plan\n", 10),
        ("loose.txt", "loose", 20),
    ] {
        std::fs::write(root.join(name), text).unwrap();
        modified(&root.join(name), ago);
    }
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    until(cx, "the newest file shown", |cx| {
        cx.debug_bounds("file-view-plan.md").is_some()
    });
    assert_eq!(kept(&shell, cx).side, ahjo_files_app::store::Side::Folders);

    click(cx, "files-side-changes");
    until(cx, "changes grouped by project", |cx| {
        cx.debug_bounds("group-proj").is_some()
    });
    assert_eq!(kept(&shell, cx).side, ahjo_files_app::store::Side::Changes);
    let group = cx.debug_bounds("group-proj").unwrap();
    let plan = cx.debug_bounds("recent-plan.md").unwrap();
    assert!(group.top() < plan.top(), "a group heads its files");
    click(cx, "group-proj");
    until(cx, "the project as a place", |cx| {
        cx.debug_bounds("files-place").is_some()
            && cx.debug_bounds("place-recent-plan.md").is_some()
            && cx.debug_bounds("place-doc-README.md").is_some()
    });
    click(cx, "place-doc-README.md");
    until(cx, "a document opened from the place", |cx| {
        cx.debug_bounds("file-view-README.md").is_some()
    });

    click(cx, "files-side-hide");
    until(cx, "the files alone", |cx| {
        cx.debug_bounds("files-list").is_none() && cx.debug_bounds("files-side-show").is_some()
    });
    assert_eq!(kept(&shell, cx).side, ahjo_files_app::store::Side::Hidden);
    cx.simulate_keystrokes("ctrl-p");
    until(cx, "the find over the file", |cx| {
        cx.debug_bounds("files-palette").is_some()
    });
    cx.simulate_input("plan");
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "a name found", |cx| {
        cx.debug_bounds("hit-plan.md").is_some()
    });
    cx.simulate_keystrokes("enter");
    until(cx, "opened, the find gone", |cx| {
        cx.debug_bounds("file-view-plan.md").is_some() && cx.debug_bounds("files-palette").is_none()
    });
    cx.simulate_keystrokes("ctrl-p");
    until(cx, "the find again", |cx| {
        cx.debug_bounds("files-palette").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "Escape closes it", |cx| {
        cx.debug_bounds("files-palette").is_none()
    });
    click(cx, "files-side-show");
    until(cx, "the side as it was", |cx| {
        cx.debug_bounds("group-proj").is_some()
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Moving through many files as an editor does: a click previews and the
/// next preview takes its place, Enter keeps it; Ctrl+G and Ctrl+Shift+O go
/// to a line and a symbol, Back returns to the line left; Ctrl+Tab goes to
/// the file shown last, Ctrl+W closes and Ctrl+Shift+T opens it again; the
/// tree marks what git says changed and its keys find a name by typing; a
/// find in the file replaces every one as one edit, and its tab, unsaved,
/// asks before it closes.
#[gpui::test]
fn moving_through_many_files_keeps_tabs_places_and_marks(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-many");
    let git = |args: &[&str]| {
        let output = ahjo_testkit::git()
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    git(&["init", "-q"]);
    let code: String = (1..=60)
        .map(|n| match n {
            10 => "fn first() {\n".to_owned(),
            40 => "fn second() {\n".to_owned(),
            12 | 42 | 50 => format!("    let needle = {n};\n"),
            _ => format!("    // line {n}\n"),
        })
        .collect();
    std::fs::write(root.join("a.rs"), &code).unwrap();
    std::fs::write(root.join("b.txt"), "bee\n").unwrap();
    std::fs::write(root.join("c.txt"), "sea\n").unwrap();
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-qm",
        "initial",
    ]);
    std::fs::write(
        root.join("a.rs"),
        code.replace("// line 30", "// line thirty"),
    )
    .unwrap();
    std::fs::write(root.join("e.txt"), "new\n").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    tree(cx, "file-row-a.rs");
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    until(cx, "what git says changed, marked", |cx| {
        cx.debug_bounds("state-a.rs-M").is_some() && cx.debug_bounds("state-e.txt-?").is_some()
    });
    assert!(
        cx.debug_bounds("state-b.txt-M").is_none(),
        "an unchanged file is not marked"
    );
    let tabs = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| {
            p.tabs
                .open
                .iter()
                .map(|t| {
                    (
                        ahjo_files_app::store::paths::base_name(&t.key.1).to_owned(),
                        t.preview,
                    )
                })
                .collect::<Vec<_>>()
        })
    };
    let shown = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| {
            p.opened
                .as_ref()
                .map(|o| o.name.clone())
                .unwrap_or_default()
        })
    };
    let line =
        |cx: &mut VisualTestContext| page.read_with(cx, |p, cx| p.code.read(cx).cursor_line());

    // A click previews; the next preview takes its tab; Enter keeps it.
    click(cx, "file-row-b.txt");
    until(cx, "b previewed", |cx| shown(cx) == "b.txt");
    click(cx, "file-row-c.txt");
    until(cx, "c in b's place", |cx| shown(cx) == "c.txt");
    assert_eq!(tabs(cx), [("c.txt".into(), true)]);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(tabs(cx), [("c.txt".into(), false)]);
    click(cx, "file-row-a.rs");
    until(cx, "a read", |cx| {
        shown(cx) == "a.rs" && cx.debug_bounds("files-edit").is_some()
    });
    page.update_in(cx, |p, w, cx| w.focus(&p.focus, cx));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(tabs(cx), [("c.txt".into(), false), ("a.rs".into(), false)]);

    // To a line, to a symbol; Back to the line left.
    cx.simulate_keystrokes("ctrl-g");
    cx.simulate_input("30");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    until(cx, "at line 30", |cx| line(cx) == 29);
    cx.simulate_keystrokes("ctrl-shift-o");
    cx.simulate_input("sec");
    cx.run_until_parked();
    until(cx, "the symbol found", |cx| {
        cx.debug_bounds("files-symbol-second").is_some()
    });
    cx.simulate_keystrokes("enter");
    until(cx, "at the symbol", |cx| line(cx) == 39);
    assert_eq!(
        page.read_with(cx, |p, cx| p.symbol_here(cx).map(|s| s.name.clone())),
        Some("second".into())
    );
    cx.simulate_keystrokes("alt-left");
    until(cx, "back at line 30", |cx| line(cx) == 29);

    // Another file, then Ctrl+Tab to the one shown before it.
    click(cx, "file-row-b.txt");
    until(cx, "b previewed", |cx| shown(cx) == "b.txt");
    cx.simulate_keystrokes("ctrl-tab");
    until(cx, "the switch", |cx| {
        cx.debug_bounds("files-switch-a.rs-lit").is_some()
    });
    cx.simulate_modifiers_change(Modifiers::none());
    until(cx, "a again, where it was", |cx| {
        shown(cx) == "a.rs" && line(cx) == 29
    });
    // On a key with none to hold (F8), each press switches at once.
    for to in ["b.txt", "a.rs"] {
        page.update_in(cx, |p, window, cx| p.switch_step(true, false, window, cx));
        until(cx, "the switch without a held key", |cx| shown(cx) == to);
    }
    page.update(cx, |p, cx| {
        let b = p
            .tabs
            .open
            .iter()
            .find(|t| t.key.1.ends_with("b.txt"))
            .unwrap()
            .key
            .clone();
        p.tabs.keep(&b);
        cx.notify();
    });
    cx.simulate_keystrokes("ctrl-pagedown");
    until(cx, "the next tab", |cx| shown(cx) == "b.txt");
    cx.simulate_keystrokes("ctrl-w");
    until(cx, "closed, the one before shown", |cx| shown(cx) == "a.rs");
    assert_eq!(tabs(cx).len(), 2);
    cx.simulate_keystrokes("ctrl-shift-t");
    until(cx, "open again", |cx| {
        shown(cx) == "b.txt" && tabs(cx).len() == 3
    });

    // Finding in the file and replacing every one, as one edit.
    click(cx, "files-tab-a.rs");
    until(cx, "a", |cx| shown(cx) == "a.rs");
    cx.simulate_keystrokes("ctrl-h");
    cx.simulate_input("needle");
    until(cx, "three found", |cx| {
        page.read_with(cx, |p, _| {
            p.infile.as_ref().is_some_and(|f| f.found.len() == 3)
        })
    });
    page.update(cx, |p, cx| {
        p.infile_with.update(cx, |f, cx| f.set("pin", false, cx))
    });
    click(cx, "files-replace-all");
    until(cx, "replaced", |cx| {
        page.read_with(cx, |p, cx| {
            p.code.read(cx).text().matches("let pin").count() == 3
        })
    });
    until(cx, "the tab unsaved", |cx| {
        cx.debug_bounds("files-tab-close-a.rs").is_some()
    });
    assert!(page.read_with(cx, |p, _| p.drafts.len() == 1));
    cx.simulate_keystrokes("escape");
    page.update_in(cx, |p, w, cx| w.focus(&p.focus, cx));
    cx.simulate_keystrokes("ctrl-w");
    until(cx, "asked before closing", |cx| {
        cx.debug_bounds("files-closing").is_some()
    });
    click(cx, "files-close-lose");
    until(cx, "closed, the edit dropped", |cx| {
        tabs(cx).len() == 2 && shown(cx) != "a.rs"
    });
    assert!(
        std::fs::read_to_string(root.join("a.rs"))
            .unwrap()
            .contains("needle")
    );

    // An edit that renames a function, discarded: the outline is the
    // file's again.
    let names = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| {
            p.symbols.iter().map(|s| s.name.clone()).collect::<Vec<_>>()
        })
    };
    click(cx, "file-row-a.rs");
    until(cx, "a again", |cx| {
        shown(cx) == "a.rs" && cx.debug_bounds("files-edit").is_some()
    });
    cx.simulate_keystrokes("ctrl-h");
    cx.simulate_input("second");
    page.update(cx, |p, cx| {
        p.infile_with.update(cx, |f, cx| f.set("other", false, cx))
    });
    click(cx, "files-replace-all");
    until(cx, "renamed", |cx| names(cx).contains(&"other".to_owned()));
    click(cx, "files-discard");
    until(cx, "the outline as saved", |cx| {
        names(cx).contains(&"second".to_owned()) && !names(cx).contains(&"other".to_owned())
    });

    // Typing a name in the tree goes to it; Space previews it.
    page.update_in(cx, |p, w, cx| w.focus(&p.focus, cx));
    cx.simulate_keystrokes("e");
    until(cx, "e picked", |cx| {
        cx.debug_bounds("picked-e.txt").is_some()
    });
    cx.simulate_keystrokes("space");
    until(cx, "e previewed", |cx| shown(cx) == "e.txt");
    assert!(tabs(cx).contains(&("e.txt".into(), true)));

    // Ctrl+Shift+F looks inside the files as you type, by file.
    cx.simulate_keystrokes("ctrl-shift-f");
    cx.simulate_input("needle");
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "found inside a.rs", |cx| {
        cx.debug_bounds("hit-file-a.rs").is_some()
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A repository of `files` (path, text) under a fresh folder, committed;
/// then `changed` written over.
fn repository(name: &str, files: &[(&str, &str)], changed: &[(&str, &str)]) -> std::path::PathBuf {
    let root = ahjo_testkit::fresh_dir(name);
    let git = |args: &[&str]| {
        let output = ahjo_testkit::git()
            .current_dir(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let write = |(path, text): &(&str, &str)| {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    git(&["init", "-q"]);
    files.iter().for_each(write);
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Test",
        "-c",
        "user.email=test@example.com",
        "commit",
        "-qm",
        "initial",
    ]);
    changed.iter().for_each(write);
    root
}

/// The Files panel beside another page makes, renames, deletes and
/// uploads through the node, as the page does: every act its menus offer
/// reaches the disk, and the page beside stays shown.
#[gpui::test]
fn every_file_act_in_the_files_panel_reaches_the_disk(cx: &mut TestAppContext) {
    let root = repository(
        "files-panel-acts",
        &[("a.rs", "a\n"), ("sub/b.txt", "b\n")],
        &[("a.rs", "changed\n")],
    );
    let outside = ahjo_testkit::fresh_dir("files-panel-acts-upload");
    std::fs::write(outside.join("dropped.txt"), "dropped").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[toy, ahjo_files_app::build], Some(url), None, window, cx)
    });
    until(cx, "node connected", |cx| {
        shell.read_with(cx, |s, cx| {
            !ahjo_app_kit::Host::new(s.hub()).nodes(cx).is_empty()
        })
    });
    cx.simulate_keystrokes("ctrl-shift-i");
    until(cx, "the panel beside the toy page, marked", |cx| {
        cx.debug_bounds("panel-right").is_some()
            && cx.debug_bounds("file-row-sub").is_some()
            && cx.debug_bounds("state-a.rs-M").is_some()
    });
    // New, over the list, makes things in the folder picked and offers
    // nothing done to that folder.
    click(cx, "files-new");
    until(cx, "New's menu", |cx| {
        cx.debug_bounds("menu-label-New folder").is_some()
    });
    assert!(cx.debug_bounds("menu-label-Delete").is_none());
    assert!(cx.debug_bounds("menu-label-Rename").is_none());
    cx.simulate_keystrokes("escape");
    menu_on(cx, "file-row-sub");
    menu(cx, "New folder");
    until(cx, "the name's field", |cx| {
        cx.debug_bounds("files-name").is_some()
    });
    cx.simulate_input("made");
    cx.simulate_keystrokes("enter");
    until(cx, "the folder made", |cx| {
        root.join("sub/made").is_dir() && cx.debug_bounds("file-row-made").is_some()
    });
    menu_on(cx, "file-row-a.rs");
    menu(cx, "Rename");
    until(cx, "the name's field", |cx| {
        cx.debug_bounds("files-name").is_some()
    });
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("renamed.rs");
    cx.simulate_keystrokes("enter");
    until(cx, "renamed", |cx| {
        root.join("renamed.rs").is_file()
            && !root.join("a.rs").exists()
            && cx.debug_bounds("file-row-renamed.rs").is_some()
    });
    menu_on(cx, "file-row-sub");
    menu(cx, "New file");
    cx.simulate_input("new.txt");
    cx.simulate_keystrokes("enter");
    until(cx, "a new file, open in the panel", |cx| {
        root.join("sub/new.txt").is_file()
            && cx.debug_bounds("file-view-new.txt").is_some()
            && cx.debug_bounds("files-save").is_some()
    });
    cx.simulate_input("written");
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "saved", |_| {
        std::fs::read_to_string(root.join("sub/new.txt"))
            .ok()
            .as_deref()
            == Some("written")
    });
    click(cx, "files-discard");
    cx.simulate_keystrokes("ctrl-shift-i");
    tree(cx, "file-row-new.txt");
    menu_on(cx, "file-row-new.txt");
    menu(cx, "Delete");
    assert!(root.join("sub/new.txt").exists(), "asked once more");
    menu(cx, "Delete");
    until(cx, "deleted", |cx| {
        !root.join("sub/new.txt").exists() && cx.debug_bounds("file-row-new.txt").is_none()
    });
    drop_files(cx, "file-row-sub", vec![outside.join("dropped.txt")]);
    until(cx, "uploaded into the folder dropped on", |_| {
        std::fs::read_to_string(root.join("sub/dropped.txt"))
            .ok()
            .as_deref()
            == Some("dropped")
    });
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("toy"));
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
    std::fs::remove_dir_all(outside).unwrap();
}

/// Changes lists what git says is not committed in a repository, a file
/// deleted there too; opening that one shows what went.
#[gpui::test]
fn changes_list_the_uncommitted_files_and_a_deleted_one_shows_what_went(cx: &mut TestAppContext) {
    let root = repository(
        "files-uncommitted",
        &[
            ("kept.rs", "fn a() {}\n"),
            ("old/gone.rs", "// gone\nfn b() {}\n"),
        ],
        &[("kept.rs", "fn a() { 1 }\n"), ("new.rs", "fn n() {}\n")],
    );
    std::fs::remove_dir_all(root.join("old")).unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    tree(cx, "file-row-kept.rs");
    click(cx, "files-side-changes");
    until(cx, "every uncommitted file, the deleted one too", |cx| {
        ["recent-kept.rs", "recent-new.rs", "recent-gone.rs"]
            .iter()
            .all(|row| cx.debug_bounds(row).is_some())
    });
    click(cx, "recent-gone.rs");
    until(cx, "what went, as a diff", |cx| {
        cx.debug_bounds("files-gone-file").is_some()
            && (cx.debug_bounds("files-diff-inline").is_some()
                || cx.debug_bounds("files-diff-sides").is_some())
    });
    page.read_with(cx, |p, _| {
        let diff = &p.opened.as_ref().unwrap().diff.as_ref().unwrap().diff;
        assert!(diff.contains("-// gone\n-fn b() {}"), "{diff}");
    });
    assert!(
        cx.debug_bounds("files-edit").is_none(),
        "nothing there to edit"
    );
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui::test]
fn a_staged_rename_has_one_changes_row_and_both_paths_say_where_it_moved(cx: &mut TestAppContext) {
    let root = repository("files-renamed", &[("old/before.rs", "fn demo() {}\n")], &[]);
    let old = root.join("old/before.rs").to_string_lossy().into_owned();
    assert!(
        ahjo_testkit::git()
            .current_dir(&root)
            .args(["mv", "old/before.rs", "after.rs"])
            .status()
            .unwrap()
            .success()
    );
    std::fs::remove_dir(root.join("old")).unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    tree(cx, "file-row-after.rs");
    click(cx, "files-side-changes");
    until(cx, "one rename row at the destination", |cx| {
        cx.debug_bounds("recent-state-after.rs-R").is_some()
    });
    assert!(cx.debug_bounds("recent-before.rs").is_none());
    click(cx, "recent-after.rs");
    until(cx, "the destination names its source", |cx| {
        cx.debug_bounds("files-Renamed from old/before.rs")
            .is_some()
    });
    assert!(cx.debug_bounds("files-new-file").is_none());

    page.update_in(cx, |p, w, cx| p.open(p.here(old), w, cx));
    until(cx, "the old path names the destination", |cx| {
        cx.debug_bounds("files-Renamed to after.rs").is_some()
            && (cx.debug_bounds("files-diff-inline").is_some()
                || cx.debug_bounds("files-diff-sides").is_some())
    });
    assert!(cx.debug_bounds("files-gone-file").is_none());
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// The changes view opens on the first change with the unchanged lines
/// around it folded, says which change of how many is in view, and N goes
/// on to the next; a fold opens on a click.
#[gpui::test]
fn the_changes_view_opens_on_the_first_change_and_steps_through_them(cx: &mut TestAppContext) {
    let before: String = (0..200).map(|i| format!("line {i}\n")).collect();
    let after = before
        .replace("line 50\n", "line fifty\n")
        .replace("line 150\n", "line one-fifty\n");
    let root = repository(
        "files-diff-steps",
        &[("long.txt", before.as_str())],
        &[("long.txt", after.as_str())],
    );
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    tree(cx, "file-row-long.txt");
    click(cx, "file-row-long.txt");
    until(cx, "Changes offered", |cx| {
        cx.debug_bounds("files-changes").is_some()
    });
    click(cx, "files-changes");
    until(cx, "the changes, folded, on the first", |cx| {
        cx.debug_bounds("files-diff-count").is_some()
            && cx.debug_bounds("files-diff-fold").is_some()
    });
    let laid = |cx: &mut gpui::VisualTestContext| {
        page.read_with(cx, |p, _| {
            let laid = p.diff_laid().unwrap();
            (
                laid.shown.len(),
                laid.starts(),
                p.opened.as_ref().unwrap().diff_at,
            )
        })
    };
    let (rows, starts, at) = laid(cx);
    assert_eq!(starts.len(), 2, "two changes");
    assert_eq!(at, 0, "on the first");
    assert!(rows < 40, "the unchanged lines are folded: {rows} rows");
    cx.simulate_keystrokes("n");
    until(cx, "N to the second", |cx| laid(cx).2 == 1);
    click(cx, "files-diff-fold");
    until(cx, "a fold opened shows its lines", |cx| laid(cx).0 > rows);
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A breadcrumb menu of a folder not read yet fills when it answers, and
/// counts what it has no room for.
#[gpui::test]
fn a_breadcrumb_menu_fills_when_its_folder_answers(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-crumb-fills");
    std::fs::create_dir(root.join("many")).unwrap();
    for i in 0..43 {
        std::fs::write(root.join(format!("many/{i:02}.txt")), "").unwrap();
    }
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    tree(cx, "file-row-many");
    let folder = root.join("many").to_string_lossy().into_owned();
    let path = root.join("many/00.txt").to_string_lossy().into_owned();
    page.update_in(cx, |p, w, cx| p.open(p.here(path), w, cx));
    until(cx, "the breadcrumb", |cx| {
        cx.debug_bounds("file-view-00.txt").is_some() && cx.debug_bounds("crumb-many").is_some()
    });
    page.update(cx, |p, _| p.tree.listings.remove(&folder));
    click(cx, "crumb-many");
    until(cx, "its files, in the menu that was open", |cx| {
        cx.debug_bounds("menu-label-00.txt").is_some()
            && cx.debug_bounds("menu-label-39.txt").is_some()
    });
    assert!(cx.debug_bounds("menu-label-40.txt").is_none());
    assert!(
        cx.debug_bounds("menu-label-3 more in the folder").is_some(),
        "the rest counted"
    );
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Open in Files gives a picture its arrows, and shows the list without
/// changing that the page was set to hide it.
#[gpui::test]
fn open_in_files_gives_a_picture_its_arrows_and_keeps_the_layout(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-hop-media");
    std::fs::write(root.join("pixel.png"), include_bytes!("pixel.png")).unwrap();
    std::fs::write(root.join("z.glb"), []).unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[toy, observed_files_panel], Some(url), None, w, cx)
    });
    until(cx, "node connected", |cx| {
        shell.read_with(cx, |s, cx| {
            !ahjo_app_kit::Host::new(s.hub()).nodes(cx).is_empty()
        })
    });
    let hidden = ahjo_files_app::store::Side::Hidden;
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    page.update_in(cx, |p, w, cx| p.set_side(hidden, w, cx));
    cx.simulate_keystrokes("ctrl-shift-o");
    slid(cx);
    tree(cx, "file-row-pixel.png");
    click(cx, "file-row-pixel.png");
    tree(cx, "file-view-pixel.png");
    click(cx, "panel-to-files");
    slid(cx);
    until(cx, "in Files, its list shown", |cx| {
        shell.read_with(cx, |s, _| s.shown_page()) == Some("files")
            && cx.debug_bounds("file-row-z.glb").is_some()
    });
    cx.simulate_keystrokes("right");
    until(cx, "the next one", |cx| {
        cx.debug_bounds("file-view-z.glb").is_some()
    });
    assert_eq!(kept(&shell, cx).side, hidden, "as it was chosen");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Markdown opened at a line shows its text, and a press shows the page.
#[gpui::test]
fn markdown_opened_at_a_line_goes_back_to_its_page(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-md-line");
    std::fs::write(root.join("guide.md"), "# Guide\n\nwords\n").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    tree(cx, "file-row-guide.md");
    let path = root.join("guide.md").to_string_lossy().into_owned();
    page.update_in(cx, |p, w, cx| p.open_at(p.here(path), Some(3), None, w, cx));
    let source = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| p.opened.as_ref().is_some_and(|o| o.source))
    };
    until(cx, "its text, at the line", |cx| {
        source(cx) && cx.debug_bounds("files-source").is_some()
    });
    click(cx, "files-source");
    until(cx, "the page", |cx| {
        !source(cx) && cx.debug_bounds("files-source").is_none()
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Changes that all fit on the screen are stepped through too.
#[gpui::test]
fn changes_that_fit_whole_are_stepped_one_at_a_time(cx: &mut TestAppContext) {
    let before: String = (0..30).map(|i| format!("line {i}\n")).collect();
    let after = before
        .replace("line 3\n", "line three\n")
        .replace("line 14\n", "line fourteen\n")
        .replace("line 25\n", "line twenty-five\n");
    let root = repository(
        "files-diff-short",
        &[("short.txt", before.as_str())],
        &[("short.txt", after.as_str())],
    );
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    tree(cx, "file-row-short.txt");
    click(cx, "file-row-short.txt");
    until(cx, "Changes offered", |cx| {
        cx.debug_bounds("files-changes").is_some()
    });
    click(cx, "files-changes");
    until(cx, "the changes", |cx| {
        cx.debug_bounds("files-diff-count").is_some()
    });
    for (key, at) in [("n", 1), ("n", 2), ("n", 2), ("shift-n", 1), ("shift-n", 0)] {
        cx.simulate_keystrokes(key);
        cx.run_until_parked();
        assert_eq!(
            page.read_with(cx, |p, _| p.opened.as_ref().unwrap().diff_at),
            at,
            "after {key}"
        );
    }
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A find inside files searches the repository of the file open, not only
/// its folder, and says so; a folder picked narrows it to that folder.
#[gpui::test]
fn a_find_inside_files_searches_the_open_files_repository(cx: &mut TestAppContext) {
    let root = repository(
        "files-repo-find",
        &[
            ("top.md", "a needle on top\n"),
            ("src/deep/x.rs", "// a needle deep down\n"),
        ],
        &[],
    );
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    tree(cx, "file-row-top.md");
    let deep = root.join("src/deep/x.rs").to_string_lossy().into_owned();
    page.update_in(cx, |p, w, cx| p.open(p.here(deep), w, cx));
    until(cx, "x.rs open", |cx| {
        cx.debug_bounds("file-view-x.rs").is_some()
    });
    let scope = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| {
            p.find
                .as_ref()
                .and_then(|f| f.inside.as_ref())
                .map(|i| i.folder.clone())
        })
    };
    let repo = root.to_string_lossy().into_owned();
    until(cx, "its repository known", |cx| {
        page.read_with(cx, |p, _| p.text_scope()) == Some(repo.clone())
    });
    page.update_in(cx, |p, w, cx| w.focus(&p.focus, cx));
    cx.simulate_keystrokes("ctrl-shift-f");
    cx.simulate_input("needle");
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "found across the repository, by file", |cx| {
        cx.debug_bounds("hit-file-top.md").is_some() && cx.debug_bounds("hit-file-x.rs").is_some()
    });
    assert_eq!(scope(cx), Some(repo));
    // A folder picked in the tree is where the next find looks.
    cx.simulate_keystrokes("escape");
    let folder = root.join("src/deep").to_string_lossy().into_owned();
    page.update_in(cx, |p, _, cx| p.show_in_tree(&p.here(&folder), cx));
    until(cx, "deep picked", |cx| {
        cx.debug_bounds("picked-deep").is_some()
    });
    page.update_in(cx, |p, w, cx| w.focus(&p.focus, cx));
    cx.simulate_keystrokes("ctrl-shift-f");
    cx.simulate_input("needle");
    cx.executor().advance_clock(Duration::from_millis(300));
    until(cx, "found in that folder alone", |cx| {
        cx.debug_bounds("hit-file-x.rs").is_some()
    });
    assert!(cx.debug_bounds("hit-file-top.md").is_none());
    assert_eq!(scope(cx), Some(folder));
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

#[gpui::test]
fn ctrl_wheel_and_ctrl_keys_zoom_the_code_and_keep_it(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-zoom");
    let text: String = (1..=200)
        .map(|n| format!("let line_{n} = {n};\n"))
        .collect();
    std::fs::write(root.join("main.rs"), &text).unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    tree(cx, "file-row-main.rs");
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    click(cx, "file-row-main.rs");
    until(cx, "the file read", |cx| {
        page.read_with(cx, |p, cx| p.code.read(cx).text().len() == text.len())
    });
    let size = |cx: &mut VisualTestContext| page.read_with(cx, |p, cx| p.code.read(cx).text_size());
    let usual = size(cx);
    let over = cx.debug_bounds("files-viewer").unwrap().center();
    // Two notches of the wheel with Ctrl, as the platforms report them.
    let wheel = |cx: &mut VisualTestContext, lines: f32, modifiers: Modifiers| {
        cx.simulate_event(gpui::ScrollEvent {
            position: over,
            delta: gpui::ScrollDelta::Lines(gpui::point(0., lines)),
            modifiers,
            ..Default::default()
        });
        cx.run_until_parked();
    };
    wheel(cx, -6., Modifiers::control());
    assert_eq!(size(cx), usual - 2., "two notches down are two steps out");
    let top = page.read_with(cx, |p, cx| p.code.read(cx).top_line());
    assert_eq!(top, 0, "the zoom did not scroll the code");
    wheel(cx, 12., Modifiers::control());
    assert_eq!(size(cx), usual + 2.);
    assert_eq!(kept(&shell, cx).text, Some((usual + 2.) as u8));
    wheel(cx, -3., Modifiers::none());
    assert_eq!(size(cx), usual + 2., "without Ctrl the wheel only scrolls");
    cx.simulate_keystrokes("ctrl--");
    assert_eq!(size(cx), usual + 1.);
    cx.simulate_keystrokes("ctrl-0");
    assert_eq!(size(cx), usual);
    assert_eq!(kept(&shell, cx).text, None, "the usual size is not kept");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A web page opened here runs: on this system, where the app has no web
/// view inside its window, in the system's browser, once for each time it
/// is opened, not again as the page draws, nor when it opens at a line or
/// comes back as a tab. Its source is a switch away, coloured, and keeps
/// what was typed in it.
#[gpui::test]
fn a_web_page_runs_once_and_its_source_is_a_switch_away(cx: &mut TestAppContext) {
    if ahjo_app_kit::web_view::SHOWS_INSIDE {
        return;
    }
    let root = ahjo_testkit::fresh_dir("files-live");
    std::fs::write(root.join("index.html"), "<p>one</p>\n<p>two</p>\n").unwrap();
    std::fs::write(root.join("other.html"), "<p>other</p>\n<p>line two</p>\n").unwrap();
    std::fs::write(root.join("note.txt"), "plain").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    tree(cx, "file-row-index.html");
    click(cx, "file-row-index.html");
    until(cx, "the page, in the browser", |cx| {
        cx.debug_bounds("files-live-outside").is_some()
    });
    for _ in 0..3 {
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    }
    let index = root.canonicalize().unwrap().join("index.html");
    assert_eq!(cx.opened_paths(), vec![index.clone()], "opened once");

    // Its source, coloured.
    click(cx, "files-source");
    until(cx, "its source", |cx| {
        cx.debug_bounds("files-live-outside").is_none() && cx.debug_bounds("files-edit").is_some()
    });
    page.read_with(cx, |p, cx| {
        let code = p.code.read(cx);
        assert!(code.text().starts_with("<p>one</p>"));
        assert!(code.lang().is_some(), "coloured as markup");
    });
    // And back.
    click(cx, "files-source");
    until(cx, "the page again", |cx| {
        cx.debug_bounds("files-live-outside").is_some()
    });
    click(cx, "files-source");
    click(cx, "files-edit");
    until(cx, "editing", |cx| cx.debug_bounds("files-save").is_some());
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("<p>draft</p>");

    // Away to another file and back as its tab: the draft, in its source,
    // and the browser not opened again.
    click(cx, "file-row-note.txt");
    until(cx, "the other file", |cx| {
        cx.debug_bounds("file-view-note.txt").is_some()
    });
    click(cx, "file-row-index.html");
    until(cx, "the draft back", |cx| {
        cx.debug_bounds("files-unsaved").is_some()
    });
    assert!(cx.debug_bounds("files-live-outside").is_none());
    page.read_with(cx, |p, cx| {
        assert_eq!(p.code.read(cx).text(), "<p>draft</p>");
    });

    // Asked at a line: its source at that line, not the browser.
    let other = root.canonicalize().unwrap().join("other.html");
    let other_path = other.to_str().unwrap().to_string();
    cx.update(|window, cx| {
        page.update(cx, |p, cx| {
            p.open_at(p.here(other_path), Some(2), None, window, cx)
        });
        // Its source from the first frame, before the file is read.
        page.read_with(cx, |p, _| {
            let o = p.opened.as_ref().expect("the file opening");
            assert_eq!(o.name, "other.html");
            assert!(
                matches!(o.show, ahjo_files_app::open::Show::Reading),
                "not read yet"
            );
            assert!(o.source, "the source, so the page never runs");
        });
    });
    until(cx, "its source at the line", |cx| {
        page.read_with(cx, |p, cx| {
            p.opened
                .as_ref()
                .is_some_and(|o| o.name == "other.html" && o.source)
                && p.code.read(cx).text().contains("line two")
                && p.code.read(cx).cursor_line() == 1
        })
    });
    assert!(cx.debug_bounds("files-live-outside").is_none());
    assert_eq!(cx.opened_paths(), vec![index], "not opened again");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// The app's scheme serves the open page's folder through the node: a file
/// in a folder of it, a script longer than any range answer whole, a range
/// of a large file, bounded and said so, and nothing outside the folder or
/// for another site.
#[gpui::test]
fn the_page_scheme_serves_its_folder_and_nothing_else(cx: &mut TestAppContext) {
    use ahjo_app_kit::web_view::{SchemeRequest, SchemeResponse};
    use ahjo_files_app::live::{Live, MOST, SCHEME};
    let root = ahjo_testkit::fresh_dir("files-scheme");
    let folder = root.join("proto");
    std::fs::create_dir_all(folder.join("my assets")).unwrap();
    std::fs::write(folder.join("index.html"), "<script src=app.js></script>").unwrap();
    std::fs::write(folder.join("my assets/style one.css"), "p { color: red }").unwrap();
    std::fs::write(root.join("secret.txt"), "secret").unwrap();
    // Larger than any one answer holds, and sparse: nothing reads it all.
    let big = std::fs::File::create(folder.join("clip.mp4")).unwrap();
    let length = 200u64 << 20;
    big.set_len(length).unwrap();
    drop(big);
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    tree(cx, "file-row-proto");
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    let (node, reach) = page.read_with(cx, |p, cx| (p.tree.node.clone(), p.host.reach(cx)));
    let reach = reach.expect("the link");
    let live = Live::default();
    let folder = folder.canonicalize().unwrap();
    let page_url = live.serve(&node, folder.to_str().unwrap(), "index.html", reach);
    let site = SchemeRequest::of(SCHEME, "GET", &page_url, vec![])
        .unwrap()
        .site;
    let ask = |path: &str, headers: Vec<(String, String)>| -> SchemeResponse {
        let asked = SchemeRequest::of(
            SCHEME,
            "GET",
            &format!("http://{SCHEME}.{site}.localhost/{path}"),
            headers,
        )
        .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        live.scheme().serve.as_ref()(asked, Box::new(move |r| tx.send(r).unwrap()));
        rx.recv_timeout(Duration::from_secs(10)).expect("an answer")
    };

    let page_answer = ask("index.html", vec![]);
    assert_eq!(page_answer.status, 200);
    assert_eq!(
        page_answer.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    let player = ask("", vec![]);
    assert_eq!(player.status, 200, "the player, at the folder's root");
    assert_eq!(
        player.header("content-type"),
        Some("text/html; charset=utf-8")
    );
    assert_eq!(player.body, ahjo_files_app::live::PLAYER.as_bytes());
    // A model's page, at the root too, and three.js from the app's own site.
    let model_url = live.show_model(
        &node,
        folder.to_str().unwrap(),
        "my model.glb",
        4,
        "#102030",
        page.read_with(cx, |p, cx| p.host.reach(cx)).unwrap(),
    );
    let model = SchemeRequest::of(SCHEME, "GET", &model_url, vec![]).unwrap();
    assert_eq!((model.site.as_str(), model.path.as_str()), (&*site, ""));
    assert_eq!(model.query, "model=my%20model.glb&open=4&bg=%23102030");
    let (tx, rx) = std::sync::mpsc::channel();
    live.answer(model, Box::new(move |r| tx.send(r).unwrap()));
    let model = rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(model.status, 200);
    assert_eq!(model.body, ahjo_files_app::live::model_page().into_bytes());
    let app = |path: &str| {
        let asked = SchemeRequest::of(
            SCHEME,
            "GET",
            &ahjo_app_kit::web_view::scheme_url(SCHEME, ahjo_files_app::live::APP_SITE, path),
            vec![],
        )
        .unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        live.answer(asked, Box::new(move |r| tx.send(r).unwrap()));
        rx.recv_timeout(Duration::from_secs(10)).unwrap()
    };
    let three = app("three.js");
    assert_eq!(three.status, 200);
    assert_eq!(
        three.header("content-type"),
        Some("text/javascript; charset=utf-8")
    );
    assert_eq!(three.body, ahjo_files_app::live::THREE);
    assert_eq!(
        app("index.html").status,
        404,
        "the app's site serves no folder"
    );
    let nested = ask("my%20assets/style%20one.css", vec![]);
    assert_eq!(nested.status, 200);
    assert_eq!(nested.body, b"p { color: red }");
    assert_eq!(
        nested.header("content-type"),
        Some("text/css; charset=utf-8")
    );

    let from = 100u64 << 20;
    let part = ask("clip.mp4", vec![("Range".into(), format!("bytes={from}-"))]);
    assert_eq!(part.status, 206);
    assert_eq!(part.header("content-type"), Some("video/mp4"));
    assert_eq!(
        part.header("content-range").map(str::to_string),
        Some(format!("bytes {from}-{}/{length}", from + MOST - 1))
    );
    assert_eq!(part.body.len() as u64, MOST);
    let small = ask("clip.mp4", vec![("Range".into(), "bytes=10-19".into())]);
    assert_eq!(small.status, 206);
    assert_eq!(small.body.len(), 10);
    assert_eq!(
        small.header("content-range"),
        Some(&*format!("bytes 10-19/{length}"))
    );
    // A script asked whole comes whole, longer than a range answer holds.
    let script: Vec<u8> = (0..MOST + (1 << 20))
        .map(|i| b'a' + (i % 26) as u8)
        .collect();
    std::fs::write(folder.join("bundle.js"), &script).unwrap();
    let whole = ask("bundle.js", vec![]);
    assert_eq!(whole.status, 200);
    assert_eq!(whole.header("content-range"), None);
    assert_eq!(whole.body.len(), script.len());
    assert!(whole.body == script, "the script's bytes, all of them");

    for escape in ["%2E%2E/secret.txt", "my%20assets/%2E%2E/%2E%2E/secret.txt"] {
        let refused = ask(escape, vec![]);
        assert_eq!(refused.status, 403, "{escape}");
        assert!(!refused.body.starts_with(b"secret"));
    }
    let elsewhere = SchemeRequest::of(
        SCHEME,
        "GET",
        &format!("http://{SCHEME}.0000.localhost/index.html"),
        vec![],
    )
    .unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    live.answer(elsewhere, Box::new(move |r| tx.send(r).unwrap()));
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(10)).unwrap().status,
        403
    );
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A right click on a file stands its menu against that file (AH84 Q1):
/// the row outlined, the menu flush under it from where it was pressed,
/// even just after a toolbar button was pressed.
#[gpui::test]
fn a_files_menu_stands_against_the_file_right_clicked(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-menu-origin");
    std::fs::write(root.join("notes.md"), "notes").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    until(cx, "the file's row", |cx| {
        cx.debug_bounds("file-row-notes.md").is_some()
    });
    // A toolbar button pressed first, and its menu let go.
    click(cx, "files-new");
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    let row = cx.debug_bounds("file-row-notes.md").unwrap();
    let at = gpui::point(row.left() + row.size.width * 0.6, row.center().y);
    cx.simulate_mouse_down(at, gpui::MouseButton::Right, Modifiers::none());
    until(cx, "row menu", |cx| {
        cx.debug_bounds("menu-label-Copy path").is_some()
    });
    let near = |a: gpui::Pixels, b: gpui::Pixels| (a - b).abs() <= gpui::px(1.);
    let outline = cx.debug_bounds("popup-origin").expect("the file outlined");
    assert!(
        near(outline.top(), row.top()) && near(outline.bottom(), row.bottom()),
        "{outline:?} on the file's row {row:?}"
    );
    let menu = cx.debug_bounds("popup").unwrap();
    assert!(
        near(menu.top(), row.bottom()) && near(menu.left(), at.x),
        "{menu:?} flush under {row:?} from {at:?}"
    );
    assert!(cx.debug_bounds("popup-close").is_none(), "a menu has no ×");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A file's menu is worked by its letters (AH84 Q2): C copies this file's
/// path. Ctrl+C is not the menu's C: it neither copies through the menu
/// nor closes it.
#[gpui::test]
fn a_files_menu_letter_does_that_files_act(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-menu-letters");
    std::fs::write(root.join("notes.md"), "notes").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[ahjo_files_app::build], Some(url), None, w, cx)
    });
    until(cx, "the file's row", |cx| {
        cx.debug_bounds("file-row-notes.md").is_some()
    });
    menu_on(cx, "file-row-notes.md");
    assert!(
        cx.debug_bounds("menu-key-Copy path").is_some(),
        "C at its head"
    );
    cx.write_to_clipboard(gpui::ClipboardItem::new_string("before".into()));
    cx.simulate_keystrokes("ctrl-c");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("menu-label-Copy path").is_some(),
        "Ctrl+C left the menu open"
    );
    assert_eq!(
        cx.read_from_clipboard().and_then(|c| c.text()).as_deref(),
        Some("before"),
        "and copied nothing through it"
    );
    cx.simulate_keystrokes("c");
    until(cx, "the menu closed", |cx| {
        cx.debug_bounds("menu-label-Copy path").is_none()
    });
    let copied = cx
        .read_from_clipboard()
        .and_then(|c| c.text())
        .unwrap_or_default();
    assert!(
        copied.ends_with("notes.md"),
        "{copied:?} is this file's path"
    );
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Six tabs of one name: the open list's rows run out of letters and the
/// rest take digits, so every file there is reached by a key.
#[gpui::test]
fn every_open_tab_is_reached_by_a_key_however_alike_their_names(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-alike");
    for i in 0..6 {
        let dir = root.join(format!("m{i}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("mod.rs"), format!("// {i}\n")).unwrap();
    }
    std::fs::write(root.join("top.txt"), "top\n").unwrap();
    let running = start(root.clone());
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (_, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    tree(cx, "file-row-top.txt");
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    let path = |i: usize| {
        root.join(format!("m{i}"))
            .join("mod.rs")
            .display()
            .to_string()
    };
    let shown = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| p.opened.as_ref().map(|o| o.path.clone()))
    };
    for i in 0..6 {
        let p = path(i);
        page.update_in(cx, |page, w, cx| page.open(page.here(p.clone()), w, cx));
        until(cx, "the tab shown", |cx| {
            shown(cx).as_deref() == Some(p.as_str())
        });
    }
    page.update_in(cx, |page, w, cx| page.open(page.here(path(0)), w, cx));
    until(cx, "the first again", |cx| shown(cx) == Some(path(0)));
    click(cx, "files-open-list");
    until(cx, "the open list", |cx| {
        cx.debug_bounds("menu-row-5").is_some()
    });
    // Five rows take M O D R S and another a letter of its own name; the
    // last row, whichever file the tabs put there, takes 1.
    let last = page.read_with(cx, |p, _| p.tabs.open.last().unwrap().key.1.clone());
    assert!(
        last.ends_with("mod.rs"),
        "a file of another name took a letter of its own"
    );
    cx.simulate_keystrokes("1");
    until(cx, "the last shown", |cx| {
        shown(cx).as_deref() == Some(last.as_str())
    });
}

const NOTE: &str = "one\ntwo\nthree\n";

/// The page with note.txt open and "my " typed before its first line.
fn with_mine<'a>(
    cx: &'a mut TestAppContext,
    running: &Served<()>,
) -> (
    gpui::Entity<ahjo_files_app::FilesPage>,
    &'a mut VisualTestContext,
) {
    let (page, cx) = with_edits(cx, running, &[]);
    tree(cx, "file-row-note.txt");
    click(cx, "file-row-note.txt");
    until(cx, "read", |cx| text_of(cx, &page) == NOTE);
    until(cx, "its Edit", |cx| cx.debug_bounds("files-edit").is_some());
    click(cx, "files-edit");
    cx.simulate_input("my ");
    assert_eq!(text_of(cx, &page), format!("my {NOTE}"));
    (page, cx)
}
fn shows(cx: &mut VisualTestContext, what: &'static str) {
    until(cx, what, |cx| cx.debug_bounds(what).is_some());
}
fn on_disk(root: &std::path::Path) -> String {
    std::fs::read_to_string(root.join("note.txt")).unwrap()
}

/// Different lines changed on disk and in the edit: Save both writes both,
/// and undoing it never takes theirs out unasked (ahjo-q7a5.1).
#[gpui::test]
fn save_both_keeps_the_edit_and_what_changed_on_disk(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-both");
    std::fs::write(root.join("note.txt"), NOTE).unwrap();
    let running = start(root.clone());
    let (page, cx) = with_mine(cx, &running);
    std::fs::write(root.join("note.txt"), "one\ntwo\ntheirs\n").unwrap();
    cx.simulate_keystrokes("ctrl-s");
    shows(cx, "files-theirs");
    shows(cx, "conflict-both");
    assert_eq!(on_disk(&root), "one\ntwo\ntheirs\n");
    // The view has the keyboard: letters reach neither text nor list, and
    // Escape goes back to the text.
    cx.simulate_keystrokes("x n f2 enter");
    assert_eq!(text_of(cx, &page), format!("my {NOTE}"));
    assert!(cx.debug_bounds("files-theirs").is_some());
    cx.simulate_keystrokes("escape");
    until(cx, "the text again", |cx| {
        cx.debug_bounds("files-theirs").is_none()
    });
    cx.simulate_input("own ");
    assert_eq!(text_of(cx, &page), format!("my own {NOTE}"));
    // Back through the words in the head.
    shows(cx, "files-changed-on-disk");
    click(cx, "files-changed-on-disk");
    shows(cx, "conflict-both");
    click(cx, "conflict-both");
    let both = "my own one\ntwo\ntheirs\n";
    until(cx, "both saved", |_| on_disk(&root) == both);
    until(cx, "nothing unsaved", |cx| {
        page.read_with(cx, |p, _| p.drafts.is_empty())
    });
    assert_eq!(text_of(cx, &page), both);
    // The caret is where it was: typing goes on after "own ".
    cx.simulate_input("!");
    assert_eq!(text_of(cx, &page), "my own !one\ntwo\ntheirs\n");
    cx.simulate_keystrokes("ctrl-z ctrl-z");
    assert_eq!(text_of(cx, &page), format!("my own {NOTE}"));
    cx.simulate_keystrokes("ctrl-s");
    shows(cx, "files-theirs");
    assert_eq!(on_disk(&root), both);
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A file renamed before its first read is answered is read by its new name
/// (ahjo-4djg).
#[gpui::test]
fn a_file_renamed_while_it_is_read_shows_its_text(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-renamed-reading");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    std::fs::write(root.join("other.txt"), "other").unwrap();
    let mut running = start(root.clone());
    let late = Late::before(&running.url);
    running.url = late.url.clone();
    let (page, cx) = with_edits(cx, &running, &["other.txt"]);
    let note = root.join("note.txt").to_string_lossy().into_owned();
    late.armed.store(true, SeqCst);
    page.update_in(cx, |p, w, cx| p.open(p.here(note), w, cx));
    late.holds(cx, 1);
    menu_on(cx, "file-row-note.txt");
    menu(cx, "Rename");
    shows(cx, "files-name");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("new.txt");
    cx.simulate_keystrokes("enter");
    until(cx, "its text", |cx| text_of(cx, &page) == "before");
    late.release.store(1, SeqCst);
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// The same line changed on both sides: saved together once a side is
/// picked, and the pick can change.
#[gpui::test]
fn a_line_both_changed_is_picked(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-pick");
    std::fs::write(root.join("note.txt"), NOTE).unwrap();
    let running = start(root.clone());
    let (page, cx) = with_mine(cx, &running);
    std::fs::write(root.join("note.txt"), "their one\ntwo\ntheirs\n").unwrap();
    cx.simulate_keystrokes("ctrl-s");
    shows(cx, "keep-theirs-0");
    assert!(cx.debug_bounds("conflict-both").is_none());
    // Nothing is picked yet, so there is nothing to save.
    cx.simulate_keystrokes("ctrl-s");
    assert!(cx.debug_bounds("files-theirs").is_some());
    click(cx, "keep-theirs-0");
    shows(cx, "conflict-both");
    click(cx, "keep-mine-0");
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "saved", |_| on_disk(&root) == "my one\ntwo\ntheirs\n");
    until(cx, "the text", |cx| {
        text_of(cx, &page) == "my one\ntwo\ntheirs\n" && cx.debug_bounds("files-theirs").is_none()
    });
    // The file goes while the view stands: Ctrl+S finds out, and the
    // keyboard is the text's again.
    cx.simulate_input("x");
    std::fs::write(root.join("note.txt"), "one\n").unwrap();
    cx.simulate_keystrokes("ctrl-s");
    shows(cx, "files-theirs");
    assert!(cx.debug_bounds("conflict-both").is_none());
    std::fs::remove_file(root.join("note.txt")).unwrap();
    cx.simulate_keystrokes("ctrl-s");
    shows(cx, "conflict-restore");
    cx.simulate_input("y");
    assert!(text_of(cx, &page).starts_with("my xyone"));
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A change on disk while the question stands is shown before anything is
/// written over it, by Save both and by Overwrite theirs.
#[gpui::test]
fn a_later_change_on_disk_is_never_overwritten_unseen(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-later");
    std::fs::write(root.join("note.txt"), NOTE).unwrap();
    let running = start(root.clone());
    let (page, cx) = with_mine(cx, &running);
    let theirs = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| {
            let o = p.opened.as_ref().unwrap();
            let seen = o.seeing.as_ref().and(o.theirs.as_ref());
            seen.and_then(|t| t.text.clone())
        })
    };
    std::fs::write(root.join("note.txt"), "one\ntwo\nsecond\n").unwrap();
    cx.simulate_keystrokes("ctrl-s");
    shows(cx, "conflict-overwrite");
    std::fs::write(root.join("note.txt"), "one\ntwo\nthird\n").unwrap();
    click(cx, "conflict-overwrite");
    until(cx, "the third text shown", |cx| {
        theirs(cx).as_deref() == Some("one\ntwo\nthird\n")
    });
    assert_eq!(on_disk(&root), "one\ntwo\nthird\n");
    std::fs::write(root.join("note.txt"), "one\ntwo\nthird\nfourth\n").unwrap();
    click(cx, "conflict-both");
    until(cx, "the fourth line shown", |cx| {
        theirs(cx).as_deref() == Some("one\ntwo\nthird\nfourth\n")
    });
    assert_eq!(on_disk(&root), "one\ntwo\nthird\nfourth\n");
    // What Save both put together is kept as the edit.
    assert_eq!(text_of(cx, &page), "my one\ntwo\nthird\n");
    click(cx, "conflict-both");
    until(cx, "all of it saved", |_| {
        on_disk(&root) == "my one\ntwo\nthird\nfourth\n"
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Undone while it is being saved, and saved twice over: whatever undo and
/// redo go back to, their lines are never taken out unasked.
#[gpui::test]
fn undo_over_save_both_never_takes_theirs_out_unasked(cx: &mut TestAppContext) {
    use std::os::unix::fs::PermissionsExt;
    let root = ahjo_testkit::fresh_dir("files-both-undone");
    let put = |text: &str| std::fs::write(root.join("note.txt"), text).unwrap();
    put(NOTE);
    let running = start(root.clone());
    let (page, cx) = with_mine(cx, &running);
    let base_is = |cx: &mut VisualTestContext, text: &str| {
        let base = page.read_with(cx, |p, _| p.opened.as_ref().unwrap().base.clone());
        base == ahjo_files_app::open::version(text.as_bytes())
    };
    let first = "one\ntwo\nfirst\n";
    put(first);
    cx.simulate_keystrokes("ctrl-s");
    shows(cx, "conflict-both");
    // The save fails after its Save both was undone.
    let lock = |mode| {
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    lock(0o555);
    page.update_in(cx, |p, w, cx| p.save_both(w, cx));
    press(cx, "ctrl-z");
    assert_eq!(text_of(cx, &page), format!("my {NOTE}"));
    // At once, so it holds whatever becomes of the file shown.
    page.read_with(cx, |p, _| {
        assert!(p.opened.as_ref().unwrap().saving.is_some());
        let draft = p.drafts.values().next().unwrap();
        assert_eq!(draft.base, ahjo_files_app::open::version(NOTE.as_bytes()));
    });
    until(cx, "the save refused", |cx| {
        page.read_with(cx, |p, _| p.opened.as_ref().unwrap().saving.is_none())
    });
    lock(0o755);
    assert!(base_is(cx, NOTE));
    cx.simulate_keystrokes("ctrl-s");
    shows(cx, "conflict-both");
    assert_eq!(on_disk(&root), first);
    click(cx, "conflict-both");
    let once = "my one\ntwo\nfirst\n";
    until(cx, "saved", |_| on_disk(&root) == once);
    until(cx, "and answered", |cx| {
        page.read_with(cx, |p, _| p.drafts.is_empty())
    });
    // A second change, a second Save both.
    let second = "my one\nsecond\nfirst\n";
    put(second);
    cx.simulate_input("own ");
    cx.simulate_keystrokes("ctrl-s");
    shows(cx, "conflict-both");
    click(cx, "conflict-both");
    let twice = "my own one\nsecond\nfirst\n";
    until(cx, "saved again", |_| on_disk(&root) == twice);
    until(cx, "and answered again", |cx| {
        page.read_with(cx, |p, _| p.drafts.is_empty())
    });
    cx.simulate_keystrokes("ctrl-z");
    assert_eq!(text_of(cx, &page), "my own one\ntwo\nfirst\n");
    assert!(base_is(cx, once));
    while text_of(cx, &page) != format!("my {NOTE}") {
        let before = text_of(cx, &page);
        cx.simulate_keystrokes("ctrl-z");
        assert_ne!(text_of(cx, &page), before, "nothing more to undo");
    }
    assert!(base_is(cx, NOTE));
    // All the way forward again: as it was saved, with nothing to ask.
    for _ in 0..12 {
        cx.simulate_keystrokes("ctrl-y");
    }
    assert_eq!(text_of(cx, &page), twice);
    assert!(base_is(cx, twice));
    assert!(page.read_with(cx, |p, _| p.drafts.is_empty()));
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Undone and then left before the save was answered: the edit is kept
/// apart from what was saved, and saving it asks.
#[gpui::test]
fn undone_and_left_while_save_both_is_on_its_way_still_asks(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-both-undone-left");
    std::fs::write(root.join("note.txt"), NOTE).unwrap();
    let running = start(root.clone());
    let (page, cx) = with_mine(cx, &running);
    std::fs::write(root.join("note.txt"), "one\ntwo\nfirst\n").unwrap();
    cx.simulate_keystrokes("ctrl-s");
    shows(cx, "conflict-both");
    page.update_in(cx, |p, w, cx| p.save_both(w, cx));
    press(cx, "ctrl-z");
    page.update(cx, |p, _| {
        assert!(p.opened.as_ref().unwrap().saving.is_some());
        p.opened = None;
    });
    let both = "my one\ntwo\nfirst\n";
    until(cx, "saved", |_| on_disk(&root) == both);
    // On disk is not yet answered: the answer is to come while it is left.
    shows(cx, "toast-Saved note.txt");
    let note = root.join("note.txt").to_string_lossy().into_owned();
    page.update_in(cx, |p, w, cx| p.open(p.here(note), w, cx));
    // The text was never taken away, so it does not show the file is read.
    until(cx, "read again", |cx| {
        page.read_with(cx, |p, _| p.opened.as_ref().unwrap().whole())
    });
    assert_eq!(text_of(cx, &page), format!("my {NOTE}"));
    page.update(cx, |p, cx| p.save(cx));
    shows(cx, "conflict-both");
    assert_eq!(on_disk(&root), both);
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Another tab, or the question about closing this one, puts the view away:
/// the text is back with the keyboard, and what is saved after is held
/// against the file as it is now, line endings kept.
#[gpui::test]
fn leaving_the_view_leaves_nothing_out_of_date_behind(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-both-left");
    let put = |text: &str| std::fs::write(root.join("note.txt"), text).unwrap();
    put(NOTE);
    std::fs::write(root.join("other.txt"), "other").unwrap();
    let running = start(root.clone());
    let (page, cx) = with_mine(cx, &running);
    put("one\r\ntwo\r\nfirst\r\n");
    cx.simulate_keystrokes("ctrl-s");
    shows(cx, "keep-theirs-0");
    let path = |name: &str| root.join(name).to_string_lossy().into_owned();
    page.update_in(cx, |p, w, cx| p.open(p.here(path("other.txt")), w, cx));
    until(cx, "the other", |cx| text_of(cx, &page) == "other");
    put("one\ntwo\nthree\r\nlater\r\n");
    page.update_in(cx, |p, w, cx| p.open(p.here(path("note.txt")), w, cx));
    until(cx, "the edit", |cx| {
        text_of(cx, &page) == format!("my {NOTE}")
    });
    assert!(cx.debug_bounds("files-theirs").is_none());
    shows(cx, "files-changed-on-disk");
    click(cx, "files-changed-on-disk");
    shows(cx, "conflict-both");
    // Asked to close, then not: the text again, and it takes the keys.
    page.update_in(cx, |p, w, cx| {
        let key = p.opened.as_ref().unwrap().key();
        p.close_tab(key, w, cx);
    });
    shows(cx, "files-closing");
    assert!(cx.debug_bounds("files-theirs").is_none());
    page.update(cx, |p, cx| p.close_cancel(cx));
    cx.simulate_input("x");
    assert!(text_of(cx, &page).contains('x'));
    cx.simulate_keystrokes("ctrl-s");
    shows(cx, "conflict-both");
    click(cx, "conflict-both");
    until(cx, "both saved", |_| {
        let now = on_disk(&root);
        now.contains("my ") && now.contains('x') && now.ends_with("three\r\nlater\r\n")
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Typing goes on while a save is refused: the editor stays, and what
/// changed waits behind "Changed on disk".
#[gpui::test]
fn a_refused_save_does_not_take_the_editor_from_typing(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-typing-on");
    std::fs::write(root.join("note.txt"), NOTE).unwrap();
    let running = start(root.clone());
    let (page, cx) = with_mine(cx, &running);
    std::fs::write(root.join("note.txt"), "one\ntwo\ntheirs\n").unwrap();
    press(cx, "ctrl-s");
    press(cx, "x");
    shows(cx, "conflict-overwrite");
    assert!(cx.debug_bounds("files-theirs").is_none());
    cx.simulate_input("y");
    assert_eq!(text_of(cx, &page), format!("my xy{NOTE}"));
    click(cx, "files-changed-on-disk");
    shows(cx, "conflict-both");
    click(cx, "conflict-both");
    until(cx, "saved", |_| on_disk(&root) == "my xyone\ntwo\ntheirs\n");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// An edit read again after its file changed still knows what it began
/// from: what changed shows, and Save both works though nothing is being
/// edited.
#[gpui::test]
fn an_edit_opened_again_after_a_change_still_saves_both(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-both-again");
    std::fs::write(root.join("note.txt"), NOTE).unwrap();
    let running = start(root.clone());
    let (page, cx) = with_mine(cx, &running);
    std::fs::write(root.join("note.txt"), "one\ntwo\ntheirs\n").unwrap();
    let path = root.join("note.txt").to_string_lossy().into_owned();
    page.update_in(cx, |p, w, cx| {
        p.opened = None;
        p.code.update(cx, |c, cx| c.set("", cx));
        p.open(p.here(path), w, cx);
    });
    until(cx, "the edit", |cx| {
        text_of(cx, &page) == format!("my {NOTE}")
    });
    assert!(!page.read_with(cx, |p, _| p.opened.as_ref().unwrap().editing));
    shows(cx, "files-changed-on-disk");
    click(cx, "files-changed-on-disk");
    shows(cx, "conflict-both");
    click(cx, "conflict-both");
    until(cx, "both saved", |_| {
        on_disk(&root) == "my one\ntwo\ntheirs\n"
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A first letter still being composed is an edit: a change on disk does
/// not replace it.
#[gpui::test]
fn a_change_on_disk_leaves_a_letter_being_composed(cx: &mut TestAppContext) {
    use gpui::EntityInputHandler;
    let root = ahjo_testkit::fresh_dir("files-composing");
    std::fs::write(root.join("note.txt"), NOTE).unwrap();
    let running = start(root.clone());
    let (page, cx) = with_edits(cx, &running, &[]);
    cx.update(|window, _| window.activate_window());
    tree(cx, "file-row-note.txt");
    click(cx, "file-row-note.txt");
    until(cx, "read", |cx| text_of(cx, &page) == NOTE);
    shows(cx, "files-edit");
    watch_once(cx);
    click(cx, "files-edit");
    let code = page.read_with(cx, |p, _| p.code.clone());
    code.update_in(cx, |c, w, cx| {
        c.replace_and_mark_text_in_range(None, "´", None, w, cx)
    });
    std::fs::write(root.join("note.txt"), "theirs\n").unwrap();
    modified(&root.join("note.txt"), 0);
    until(cx, "told it changed", |cx| {
        watch_once(cx);
        cx.debug_bounds("files-changed-on-disk").is_some()
    });
    assert_eq!(text_of(cx, &page), format!("´{NOTE}"));
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// The first panel's tabs as the settings keep them now: each one's label
/// and place.
fn left_now(
    shell: &gpui::Entity<ahjo_app_shell::Shell>,
    cx: &mut VisualTestContext,
) -> Vec<(String, Option<String>)> {
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |h, cx| {
            h.keep_panels(cx);
            let kept = h.settings.panels.clone().expect("a panel is kept");
            let tabs = kept.all[0].parts[0].tabs.iter();
            tabs.map(|t| (t.label.clone(), t.place.clone())).collect()
        })
    })
}

/// After a restart a picture comes back without the keyboard and a web page
/// without the browser, which nobody asked for; the list at its folder.
#[gpui::test]
fn what_the_panel_had_comes_back_unasked(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-come-back");
    let sub = root.join("sub");
    std::fs::create_dir(&sub).unwrap();
    std::fs::write(sub.join("inner.txt"), "in").unwrap();
    std::fs::write(root.join("pixel.png"), include_bytes!("pixel.png")).unwrap();
    std::fs::write(root.join("page.html"), "<p>Hello</p>").unwrap();
    let running = start(root.clone());
    let settings = ahjo_testkit::fresh_dir("files-come-back-settings");
    let file = |name: &str| {
        let name = format!("file/{}/{}", running.id, root.join(name).display());
        serde_json::json!({ "page": "files", "name": name, "node": *running.id })
    };
    let folder = sub.display().to_string();
    let mut list = serde_json::json!({ "page": "files", "name": "files", "place": folder });
    list["node"] = running.id.clone().into();
    let tabs = vec![file("pixel.png"), file("page.html"), list];
    let path = ahjo_testkit::app::left_open(&settings, tabs, 0);
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[toy, observed_files_panel], Some(url), Some(path), w, cx)
    });
    until(cx, "the picture", |cx| {
        cx.debug_bounds("zoom-fit").is_some()
    });
    let part = cx.update(|w, cx| shell.read(cx).hub().read(cx).focused_part(w, cx));
    assert!(part.is_none(), "the keyboard stays on the page");
    let html = leak(format!(
        "panel-tab-files/file/{}/{}",
        running.id,
        root.join("page.html").display()
    ));
    click(cx, html);
    until(cx, "the web page's tab", |cx| {
        left_now(&shell, cx)[1].0 == "page.html"
    });
    for _ in 0..20 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(cx.opened_paths().is_empty());
    click(cx, "panel-tab-files/files");
    until(cx, "the list, its folder open", |cx| {
        cx.debug_bounds("file-row-inner.txt").is_some()
    });
    assert_eq!(left_now(&shell, cx)[2], ("Files".into(), Some(folder)));
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A read from before a refused save, answered after it, says nothing of the
/// file that refused it: the question stays (ahjo-kquw).
#[gpui::test]
fn a_read_from_before_a_refused_save_leaves_its_question(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-question-late");
    std::fs::write(root.join("note.txt"), NOTE).unwrap();
    let mut running = start(root.clone());
    let late = Late::before(&running.url);
    running.url = late.url.clone();
    let (page, cx) = with_mine(cx, &running);
    let note = root.join("note.txt").to_string_lossy().into_owned();
    late.armed.store(true, SeqCst);
    page.update_in(cx, |p, w, cx| {
        p.opened = None;
        p.open(p.here(note), w, cx);
    });
    late.holds(cx, 1);
    std::fs::write(root.join("note.txt"), "one\ntwo\ntheirs\n").unwrap();
    late.armed.store(true, SeqCst);
    page.update(cx, |p, cx| p.save(cx));
    // Refused: the question's own read is on its way too.
    late.holds(cx, 2);
    late.release.store(1, SeqCst);
    settle(cx);
    late.release.store(2, SeqCst);
    shows(cx, "conflict-both");
    click(cx, "conflict-both");
    until(cx, "both saved", |_| {
        on_disk(&root) == "my one\ntwo\ntheirs\n"
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Save on the closing question, pressed while an earlier save is on its
/// way, saves what was typed after that one too, and closes (ahjo-143l).
#[gpui::test]
fn save_and_close_during_a_save_saves_what_was_typed_since(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-close-typed");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    let running = start(root.clone());
    let (page, cx) = with_edits(cx, &running, &["note.txt"]);
    let note = key_of(&running, &root, "note.txt");
    page.update(cx, |p, cx| p.save(cx));
    press(cx, "x");
    page.update_in(cx, |p, w, cx| {
        assert!(p.opened.as_ref().unwrap().saving.is_some());
        p.close_tab(note, w, cx);
        p.close_saving(true, w, cx);
    });
    until(cx, "closed", |cx| {
        page.read_with(cx, |p, _| p.opened.is_none())
    });
    assert_eq!(on_disk(&root), "editedx");
    assert!(page.read_with(cx, |p, _| p.drafts.is_empty()));
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// So it does when another file is shown before the earlier save lands,
/// and that file stays shown (ahjo-143l).
#[gpui::test]
fn save_and_close_finishes_after_another_file_is_shown(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-close-typed-left");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    std::fs::write(root.join("other.txt"), "other").unwrap();
    let mut running = start(root.clone());
    let late = Late::holding(&running.url, "PUT", Holds::Answer);
    running.url = late.url.clone();
    let (page, cx) = with_edits(cx, &running, &["note.txt"]);
    let note = key_of(&running, &root, "note.txt");
    let other = key_of(&running, &root, "other.txt");
    late.armed.store(true, SeqCst);
    page.update(cx, |p, cx| p.save(cx));
    late.holds(cx, 1);
    press(cx, "x");
    page.update_in(cx, |p, w, cx| {
        p.close_tab(note.clone(), w, cx);
        p.close_saving(true, w, cx);
        p.show_tab(other.clone(), w, cx);
    });
    late.release.store(1, SeqCst);
    until(cx, "closed", |cx| {
        page.read_with(cx, |p, _| p.tabs.at(&note).is_none())
    });
    assert_eq!(on_disk(&root), "editedx");
    page.read_with(cx, |p, _| {
        assert!(p.drafts.is_empty());
        assert_eq!(p.opened.as_ref().unwrap().key(), other);
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Save in an editor with nothing typed in it, over a file that changed,
/// asks nothing: there is no edit to keep, and the file shows as it is now.
#[gpui::test]
fn saving_with_nothing_typed_shows_what_changed_on_disk(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-save-nothing");
    std::fs::write(root.join("note.txt"), NOTE).unwrap();
    let running = start(root.clone());
    let (page, cx) = with_mine(cx, &running);
    for _ in 0..3 {
        cx.simulate_keystrokes("backspace");
    }
    assert!(page.read_with(cx, |p, _| p.drafts.is_empty()));
    std::fs::write(root.join("note.txt"), "theirs\n").unwrap();
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "theirs", |cx| text_of(cx, &page) == "theirs\n");
    assert!(page.read_with(cx, |p, _| p.opened.as_ref().unwrap().asks.is_none()));
    assert_eq!(on_disk(&root), "theirs\n");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// What git says is of one node's files: another with the same paths does
/// not take its marks, and coming back reads them again (ahjo-143l).
#[gpui::test]
fn what_git_says_stays_with_its_node(cx: &mut TestAppContext) {
    let root = repository(
        "files-status-node",
        &[("note.txt", "before\n")],
        &[("note.txt", "after\n")],
    );
    // The repository is in a folder closed in the list, which asks nothing.
    let outer = ahjo_testkit::fresh_dir("files-status-node-outer");
    let inner = outer.join("repo");
    std::fs::rename(&root, &inner).unwrap();
    let running = start(outer.clone());
    let (page, cx) = with_edits(cx, &running, &[]);
    tree(cx, "file-row-repo");
    let here = key_of(&running, &inner, "note.txt");
    let marked = |cx: &mut VisualTestContext| {
        until(cx, "marked as changed", |cx| {
            page.read_with(cx, |p, _| p.states.contains_key(&here.1))
        });
    };
    page.update_in(cx, |p, w, cx| p.open(p.here(here.1.clone()), w, cx));
    until(cx, "read", |cx| text_of(cx, &page) == "after\n");
    marked(cx);
    let there = ("elsewhere".to_owned(), here.1.clone());
    page.update_in(cx, |p, w, cx| {
        p.show_tab(there.clone(), w, cx);
        assert!(p.states.is_empty(), "another node's file");
        p.show_tab(here.clone(), w, cx);
    });
    marked(cx);
    drop(running);
    std::fs::remove_dir_all(outer).unwrap();
}

/// A file named from `~`, where home is no root but a folder in it is, has
/// the one tab its full path has (ahjo-58kq).
#[gpui::test]
fn a_file_named_from_a_home_that_is_no_root_has_one_tab(cx: &mut TestAppContext) {
    let home = ahjo_testkit::fresh_dir("files-home-no-root");
    let root = home.join("work");
    std::fs::create_dir(&root).unwrap();
    for name in ["one.txt", "two.txt"] {
        std::fs::write(root.join(name), "text").unwrap();
    }
    let running = start_with_terminal(root.clone(), None, Some(home.clone()));
    let (shell, page, cx) = in_panel(cx, &running);
    let host = shell.read_with(cx, |s, _| {
        ahjo_app_kit::Host::new(s.hub()).for_page("toy", &[])
    });
    let whole = |name: &str| root.join(name).to_string_lossy().into_owned();
    let from_home = |name: &str| format!("~/work/{name}");
    for (name, paths) in [
        ("one.txt", [from_home("one.txt"), whole("one.txt")]),
        ("two.txt", [whole("two.txt"), from_home("two.txt")]),
    ] {
        for path in paths {
            let ask = ahjo_app_kit::Ask::OpenPath {
                node: ahjo_core::NodeId(running.id.clone()),
                path,
                beside: true,
            };
            cx.update(|_, cx| host.ask(ask, cx).unwrap());
            settle(cx);
            tree(cx, leak(format!("file-view-{name}")));
            assert_eq!(panel_labels(&shell, cx), ["Files", name]);
            let open = page.read_with(cx, |p, cx| {
                let tab = p.panel_tabs()[0].read(cx);
                tab.opened.as_ref().unwrap().path.clone()
            });
            assert_eq!(open, whole(name));
        }
    }
    drop(running);
    std::fs::remove_dir_all(home).unwrap();
}

/// Renames note.txt in the list to new.txt.
fn rename_note(cx: &mut VisualTestContext) {
    menu_on(cx, "file-row-note.txt");
    menu(cx, "Rename");
    shows(cx, "files-name");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("new.txt");
    cx.simulate_keystrokes("enter");
    shows(cx, "file-row-new.txt");
}

/// Back goes to a file by the name it was given since (ahjo-58kq).
#[gpui::test]
fn back_goes_to_a_renamed_file_by_its_new_name(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-back-renamed");
    std::fs::write(root.join("note.txt"), "the note").unwrap();
    std::fs::write(root.join("other.txt"), "other").unwrap();
    let running = start(root.clone());
    let (page, cx) = with_edits(cx, &running, &[]);
    for (row, text) in [
        ("file-row-note.txt", "the note"),
        ("file-row-other.txt", "other"),
    ] {
        tree(cx, row);
        click(cx, row);
        until(cx, "read", |cx| text_of(cx, &page) == text);
    }
    rename_note(cx);
    page.update_in(cx, |p, w, cx| p.travel(true, w, cx));
    until(cx, "the note", |cx| text_of(cx, &page) == "the note");
    page.read_with(cx, |p, _| {
        assert_eq!(p.opened.as_ref().unwrap().name, "new.txt");
        assert_eq!(p.tabs.open.len(), 2);
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// An edit whose file went with its folder is saved back, the folders made
/// again; and it is asked only once it is known that the file went, not
/// first as if it had changed (ahjo-63oi).
#[gpui::test]
fn an_edit_is_saved_back_with_the_folder_that_went(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-folder-went");
    let folder = root.join("sub/deep");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("note.txt"), "before").unwrap();
    let mut running = start(root.clone());
    let late = Late::before(&running.url);
    running.url = late.url.clone();
    let (page, cx) = with_edits(cx, &running, &[]);
    tree(cx, "file-row-sub");
    let note = folder.join("note.txt").to_string_lossy().into_owned();
    page.update_in(cx, |p, w, cx| p.open(p.here(note), w, cx));
    begin_edit(cx, &page, "note.txt");
    std::fs::remove_dir_all(root.join("sub")).unwrap();
    late.armed.store(true, SeqCst);
    cx.simulate_keystrokes("ctrl-s");
    late.holds(cx, 1);
    cx.run_until_parked();
    assert!(cx.debug_bounds("conflict-copy").is_none(), "not known yet");
    late.release.store(1, SeqCst);
    shows(cx, "conflict-restore");
    click(cx, "conflict-restore");
    until(cx, "saved back", |cx| {
        std::fs::read(folder.join("note.txt")).is_ok_and(|b| b == b"edited")
            && page.read_with(cx, |p, _| p.drafts.is_empty())
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Saved back with its folder though another file is shown before the
/// folder is made again (ahjo-63oi).
#[gpui::test]
fn saving_back_with_the_folder_goes_on_with_another_file_shown(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-folder-went-left");
    let folder = root.join("sub/deep");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("note.txt"), "before").unwrap();
    std::fs::write(root.join("other.txt"), "other").unwrap();
    let mut running = start(root.clone());
    let late = Late::holding(&running.url, "POST", Holds::Answer);
    running.url = late.url.clone();
    let (page, cx) = with_edits(cx, &running, &[]);
    tree(cx, "file-row-sub");
    let note = folder.join("note.txt").to_string_lossy().into_owned();
    page.update_in(cx, |p, w, cx| p.open(p.here(note), w, cx));
    begin_edit(cx, &page, "note.txt");
    std::fs::remove_dir_all(root.join("sub")).unwrap();
    cx.simulate_keystrokes("ctrl-s");
    shows(cx, "conflict-restore");
    // The first try is refused, its folder being gone, once another shows.
    late.armed.store(true, SeqCst);
    click(cx, "conflict-restore");
    late.holds(cx, 1);
    click(cx, "file-row-other.txt");
    until(cx, "the other", |cx| text_of(cx, &page) == "other");
    late.release.store(1, SeqCst);
    until(cx, "saved back", |cx| {
        page.read_with(cx, |p, _| p.drafts.is_empty())
    });
    assert_eq!(std::fs::read(folder.join("note.txt")).unwrap(), b"edited");
    assert_eq!(text_of(cx, &page), "other");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Undone to the text the file had, before the first try to save it back is
/// refused: that text is on no disk, so it is saved back all the same
/// (ahjo-qwe0).
#[gpui::test]
fn an_edit_undone_while_it_is_saved_back_is_still_saved_back(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-folder-went-undone");
    let folder = root.join("sub/deep");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("note.txt"), "before").unwrap();
    let mut running = start(root.clone());
    let late = Late::holding(&running.url, "POST", Holds::Answer);
    running.url = late.url.clone();
    let (page, cx) = with_edits(cx, &running, &[]);
    tree(cx, "file-row-sub");
    let note = folder.join("note.txt").to_string_lossy().into_owned();
    page.update_in(cx, |p, w, cx| p.open(p.here(note), w, cx));
    begin_edit(cx, &page, "note.txt");
    std::fs::remove_dir_all(root.join("sub")).unwrap();
    cx.simulate_keystrokes("ctrl-s");
    shows(cx, "conflict-restore");
    late.armed.store(true, SeqCst);
    click(cx, "conflict-restore");
    late.holds(cx, 1);
    page.update_in(cx, |p, w, cx| {
        ahjo_app_kit::widgets::code::Code::focus(&p.code, w, cx)
    });
    until(cx, "undone", |cx| {
        cx.simulate_keystrokes("ctrl-z");
        text_of(cx, &page) == "before"
    });
    late.release.store(1, SeqCst);
    until(cx, "saved back", |cx| {
        std::fs::read(folder.join("note.txt")).is_ok_and(|b| b == b"before")
            && page.read_with(cx, |p, _| p.drafts.is_empty())
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// Discarded while it is being saved back where its folder went too, an edit
/// writes nothing: neither the folder nor the text it began from (ahjo-qwe0,
/// from its review).
#[gpui::test]
fn an_edit_discarded_while_it_is_saved_back_writes_nothing(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-folder-went-discarded");
    let folder = root.join("sub/deep");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("note.txt"), "before").unwrap();
    let mut running = start(root.clone());
    let late = Late::holding(&running.url, "POST", Holds::Answer);
    running.url = late.url.clone();
    let (page, cx) = with_edits(cx, &running, &[]);
    tree(cx, "file-row-sub");
    let note = folder.join("note.txt").to_string_lossy().into_owned();
    page.update_in(cx, |p, w, cx| p.open(p.here(note), w, cx));
    begin_edit(cx, &page, "note.txt");
    std::fs::remove_dir_all(root.join("sub")).unwrap();
    cx.simulate_keystrokes("ctrl-s");
    shows(cx, "conflict-restore");
    late.armed.store(true, SeqCst);
    click(cx, "conflict-restore");
    late.holds(cx, 1);
    page.update_in(cx, |p, w, cx| p.discard(w, cx));
    late.release.store(1, SeqCst);
    until(cx, "the save is over", |cx| {
        page.read_with(cx, |p, _| {
            p.opened.as_ref().is_none_or(|o| o.saving.is_none()) && p.drafts.is_empty()
        })
    });
    assert!(!root.join("sub").exists(), "nothing was written");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// What was said of a name refused goes once another is accepted, and when
/// the naming is given up (ahjo-e8o5).
#[gpui::test]
fn a_refused_names_message_goes_with_the_naming(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-name-refused");
    std::fs::write(root.join("note.txt"), "before").unwrap();
    let running = start(root.clone());
    let (_, cx) = with_edits(cx, &running, &[]);
    tree(cx, "file-row-note.txt");
    let shell = cx.update(|w, _| w.root::<ahjo_app_shell::Shell>().flatten().unwrap());
    let refused = |cx: &mut VisualTestContext| {
        click(cx, "files-new");
        menu(cx, "New file");
        cx.simulate_input("note.txt");
        cx.simulate_keystrokes("enter");
        until(cx, "refused", |cx| {
            status(&shell, cx).contains("already has that name")
        });
    };
    refused(cx);
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("new.txt");
    cx.simulate_keystrokes("enter");
    shows(cx, "file-view-new.txt");
    assert_eq!(status(&shell, cx), "");
    refused(cx);
    cx.simulate_keystrokes("escape");
    until(cx, "given up", |cx| cx.debug_bounds("files-name").is_none());
    assert_eq!(status(&shell, cx), "");
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// A file renamed while its save is on its way takes that save as its own,
/// whichever the node did first and whether it is shown: the next save asks
/// nothing (ahjo-uvur).
#[gpui::test]
fn a_file_renamed_during_its_save_does_not_conflict_with_it(cx: &mut TestAppContext) {
    for (holds, is_left) in [
        (Holds::Answer, false),
        (Holds::Answer, true),
        (Holds::Request, false),
        (Holds::Request, true),
    ] {
        let mut cx = cx.clone();
        let root = ahjo_testkit::fresh_dir("files-renamed-saving");
        std::fs::write(root.join("note.txt"), "before").unwrap();
        std::fs::write(root.join("other.txt"), "other").unwrap();
        let mut running = start(root.clone());
        let late = Late::holding(&running.url, "PUT", holds);
        running.url = late.url.clone();
        let (page, cx) = with_edits(&mut cx, &running, &["note.txt"]);
        late.armed.store(true, SeqCst);
        page.update(cx, |p, cx| p.save(cx));
        late.holds(cx, 1);
        if is_left {
            click(cx, "file-row-other.txt");
            until(cx, "the other", |cx| text_of(cx, &page) == "other");
        }
        rename_note(cx);
        late.release.store(1, SeqCst);
        until(cx, "saved", |cx| {
            page.read_with(cx, |p, _| p.drafts.is_empty())
        });
        let new = root.join("new.txt");
        assert_eq!(std::fs::read(&new).unwrap(), b"edited");
        assert!(!root.join("note.txt").exists());
        let key = key_of(&running, &root, "new.txt");
        page.update_in(cx, |p, w, cx| {
            p.show_tab(key, w, cx);
            p.edit(w, cx);
        });
        until(cx, "its text", |cx| text_of(cx, &page) == "edited");
        let code = page.read_with(cx, |p, _| p.code.clone());
        cx.update(|w, cx| ahjo_app_kit::widgets::code::Code::focus(&code, w, cx));
        cx.simulate_input("x");
        page.update(cx, |p, cx| p.save(cx));
        until(cx, "saved again", |cx| {
            page.read_with(cx, |p, _| {
                assert!(p.opened.as_ref().unwrap().asks.is_none());
                p.drafts.is_empty()
            })
        });
        assert!(std::fs::read(&new).unwrap().contains(&b'x'));
        drop(running);
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// After a restart the tab shown says what tells its file from one of the
/// same name whose tab still waits to be shown (ahjo-xbgn).
#[gpui::test]
fn a_file_brought_back_is_told_from_one_still_waiting(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-twins-back");
    for folder in ["a", "b"] {
        std::fs::create_dir(root.join(folder)).unwrap();
        std::fs::write(root.join(folder).join("same.txt"), folder).unwrap();
    }
    let running = start(root.clone());
    let settings = ahjo_testkit::fresh_dir("files-twins-back-settings");
    let file = |name: &str| {
        let name = format!("file/{}/{}", running.id, root.join(name).display());
        serde_json::json!({ "page": "files", "name": name, "node": *running.id })
    };
    let tabs = vec![file("a/same.txt"), file("b/same.txt")];
    let path = ahjo_testkit::app::left_open(&settings, tabs, 0);
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[toy, observed_files_panel], Some(url), Some(path), w, cx)
    });
    shows(cx, "file-view-same.txt");
    let waiting = ahjo_testkit::app::LEFT_TAB;
    assert_eq!(panel_labels(&shell, cx), ["a/same.txt", waiting]);
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// What a [`Door`] does with what comes to it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Way {
    Open,
    /// The node is out of reach, its links cut.
    Shut,
    /// Taken, and never answered.
    Hung,
    /// The node was upgraded past this app: its link is refused, and what it
    /// is asked over HTTP still done.
    Newer,
}

/// The way to a node from the app, which runs on whatever the door does and
/// answers at the same address once it opens again.
struct Door {
    url: String,
    way: tokio::sync::watch::Sender<Way>,
    /// What the app asked the node to do, each by its address.
    asked: Arc<std::sync::Mutex<Vec<String>>>,
    _runtime: tokio::runtime::Runtime,
}
impl Door {
    fn to(node: &str) -> Door {
        let node = node.trim_start_matches("http://").to_owned();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let listener = runtime
            .block_on(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (way, watched) = tokio::sync::watch::channel(Way::Open);
        let asked = Arc::<std::sync::Mutex<Vec<String>>>::default();
        let heard = asked.clone();
        runtime.spawn(async move {
            while let Ok((mut from, _)) = listener.accept().await {
                let (node, mut watched) = (node.clone(), watched.clone());
                let heard = heard.clone();
                tokio::spawn(async move {
                    let way = *watched.borrow_and_update();
                    let pass = async {
                        match way {
                            Way::Shut => return,
                            Way::Hung => std::future::pending().await,
                            Way::Open | Way::Newer => {}
                        }
                        let Ok(mut to) = tokio::net::TcpStream::connect(node).await else {
                            return;
                        };
                        let ((mut asks, mut answers), (mut node, mut to)) =
                            (from.split(), to.split());
                        let said = async {
                            if way == Way::Open {
                                let _ = tokio::io::copy(&mut node, &mut answers).await;
                            } else {
                                as_newer(&mut node, &mut answers).await;
                            }
                        };
                        tokio::select! {
                            _ = hears(&mut asks, &mut to, &heard) => {}
                            _ = said => {}
                        }
                    };
                    tokio::select! {
                        _ = pass => {}
                        _ = watched.changed() => {}
                    }
                });
            }
        });
        Door {
            url,
            way,
            asked,
            _runtime: runtime,
        }
    }
    fn set(&self, way: Way) {
        self.way.send(way).unwrap();
    }
    /// Whether the app asked the node for `what`.
    fn was_asked(&self, what: &str) -> bool {
        self.asked.lock().unwrap().iter().any(|a| a.contains(what))
    }
}

/// Passes on what the app asks, and keeps the address of each thing done.
async fn hears(
    app: &mut (impl tokio::io::AsyncRead + Unpin),
    node: &mut (impl tokio::io::AsyncWrite + Unpin),
    heard: &std::sync::Mutex<Vec<String>>,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let mut buf = vec![0; 65536];
    while let Ok(n @ 1..) = app.read(&mut buf).await {
        let said = String::from_utf8_lossy(&buf[..n]);
        let done = said.lines().next().filter(|l| l.starts_with('P'));
        heard.lock().unwrap().extend(done.map(str::to_owned));
        if node.write_all(&buf[..n]).await.is_err() {
            return;
        }
    }
}

/// Passes on what a node says, its hello naming the next protocol.
async fn as_newer(
    node: &mut (impl tokio::io::AsyncRead + Unpin),
    app: &mut (impl tokio::io::AsyncWrite + Unpin),
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let said = |protocol: u32| format!("\"protocol\":{protocol}").into_bytes();
    let (own, next) = (said(ahjo_core::PROTOCOL), said(ahjo_core::PROTOCOL + 1));
    assert_eq!(own.len(), next.len());
    let mut buf = vec![0; 65536];
    while let Ok(n @ 1..) = node.read(&mut buf).await {
        if let Some(at) = buf[..n].windows(own.len()).position(|w| w == own) {
            buf[at..at + own.len()].copy_from_slice(&next);
        }
        if app.write_all(&buf[..n]).await.is_err() {
            return;
        }
    }
}

fn redial(shell: &gpui::Entity<ahjo_app_shell::Shell>, cx: &mut VisualTestContext) {
    shell.update(cx, |s, cx| s.hub().update(cx, |hub, cx| hub.redial(cx)));
}

/// The device shown goes offline: the other is a click away and works, and
/// what was open and typed on the first is saved there, and only there, once
/// it is back (ahjo-rb77). Whichever of the two it is.
fn one_of_two_goes_offline(cx: &mut TestAppContext, name: &str, first_goes: bool) {
    let roots = ["a", "b"].map(|n| ahjo_testkit::fresh_dir(&format!("{name}-{n}")));
    let nodes = roots.clone().map(start);
    let doors = [Door::to(&nodes[0].url), Door::to(&nodes[1].url)];
    for (root, text) in roots.iter().zip(["of a\n", "of b\n"]) {
        std::fs::write(root.join("note.txt"), text).unwrap();
    }
    let (goes, stays) = if first_goes { (0, 1) } else { (1, 0) };
    let settings = roots[0].join("settings.json");
    let mut saved = serde_json::json!({"node": doors[0].url, "others": [doors[1].url]});
    // Without names of their own, two nodes of one device are called by more
    // than the list has room for: each can be pressed all the same.
    if !first_goes {
        for (n, name) in ["desk", "the laptop in the study upstairs"]
            .into_iter()
            .enumerate()
        {
            saved["nodes"][&nodes[n].id] = serde_json::json!({"name": name, "device": name, "environment": "linux", "address": doors[n].url});
        }
    }
    std::fs::write(&settings, saved.to_string()).unwrap();

    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], None, Some(settings), w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    let choice = |n: usize| leak(format!("files-node-{}", nodes[n].id));
    let offline = leak(format!("{}-offline", choice(goes)));
    let note = |n: usize| key_of(&nodes[n], &roots[n], "note.txt");
    let on_disk = |n: usize| std::fs::read_to_string(roots[n].join("note.txt")).unwrap();

    until(cx, "both devices", |cx| {
        cx.debug_bounds(choice(goes)).is_some() && cx.debug_bounds(choice(stays)).is_some()
    });
    // Both stand in the list's column, a short name whole beside a long one.
    let stand = |cx: &mut VisualTestContext| {
        let list = cx.debug_bounds("files-list").unwrap();
        let [a, b] = [0, 1].map(|n| cx.debug_bounds(choice(n)).unwrap());
        assert!(a.right() <= b.left() + gpui::px(1.) && b.right() <= list.right());
        assert!(first_goes || a.size.width > gpui::px(56.), "{a:?}");
    };
    stand(cx);
    click(cx, choice(goes));
    until(cx, "its files", |cx| {
        page.read_with(cx, |p, _| p.tree.row(&note(goes).1).is_some())
    });
    tree(cx, "file-row-note.txt");
    click(cx, "file-row-note.txt");
    begin_edit(cx, &page, "note.txt");

    doors[goes].set(Way::Shut);
    until(cx, "said to be offline", |cx| {
        cx.debug_bounds(offline).is_some()
    });
    assert!(cx.debug_bounds(choice(stays)).is_some(), "the other one");
    assert!(cx.debug_bounds("files-kept-here").is_some());
    assert!(cx.debug_bounds("file-row-note.txt").is_some(), "its list");
    stand(cx);
    // Dialled again and not answered, it is as offline as it was.
    doors[goes].set(Way::Hung);
    redial(&shell, cx);
    std::thread::sleep(Duration::from_millis(200));
    cx.run_until_parked();
    assert!(cx.debug_bounds(offline).is_some());
    assert!(cx.debug_bounds("files-kept-here").is_some());
    doors[goes].set(Way::Shut);
    assert_eq!(text_of(cx, &page), "edited");
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "why it is not saved", |cx| {
        status(&shell, cx).contains("is offline. Your edit is kept here.")
    });
    assert!(page.read_with(cx, |p, _| p.drafts.contains_key(&note(goes))));

    // What is being found is looked for on the device chosen.
    page.update_in(cx, |p, w, cx| {
        ahjo_app_kit::widgets::field::focus(&p.query, w, cx)
    });
    cx.simulate_input("note");
    click(cx, choice(stays));
    until(cx, "found on the other", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        page.read_with(cx, |p, _| {
            let found = p.find.as_ref().map(|f| f.matches());
            found.is_some_and(|m| m.iter().any(|m| m.path == note(stays).1))
        })
    });
    cx.simulate_keystrokes("enter");
    until(cx, "the other one's file", |cx| {
        page.read_with(cx, |p, _| {
            p.opened.as_ref().is_some_and(|o| o.key() == note(stays))
        })
    });
    begin_edit(cx, &page, "note.txt");
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "saved on the other", |_| on_disk(stays) == "edited");

    // Its tab shows the edit again while it is away, and it stays its own.
    page.update_in(cx, |p, w, cx| p.show_tab(note(goes), w, cx));
    cx.run_until_parked();
    assert_eq!(text_of(cx, &page), "edited");
    assert!(cx.debug_bounds("files-kept-here").is_some());
    until(cx, "nothing found of the other's", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        let why = shell.read_with(cx, |s, cx| {
            let host = ahjo_app_kit::Host::new(s.hub());
            format!("{} is offline", host.node_name(&nodes[goes].id, cx))
        });
        cx.debug_bounds(leak(format!("files-note-{why}"))).is_some()
    });
    cx.simulate_input(" later");
    std::fs::write(roots[stays].join("note.txt"), "of the other\n").unwrap();

    doors[goes].set(Way::Open);
    redial(&shell, cx);
    until(cx, "it back", |cx| {
        cx.debug_bounds(offline).is_none() && cx.debug_bounds("files-kept-here").is_none()
    });
    assert!(on_disk(goes).starts_with("of "), "nothing saved unasked");
    until(cx, "found there now", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        page.read_with(cx, |p, _| {
            let found = p.find.as_ref().map(|f| f.matches());
            found.is_some_and(|m| m.iter().any(|m| m.path == note(goes).1))
        })
    });
    let typed = text_of(cx, &page);
    assert!(typed.contains("later"), "{typed}");
    page.update(cx, |p, cx| p.save(cx));
    until(cx, "saved where it was opened", |_| on_disk(goes) == typed);
    assert_eq!(on_disk(stays), "of the other\n");

    // One the user hides is not offered, nor said to be offline.
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |hub, cx| {
            hub.settings.off.insert(doors[1].url.clone());
            hub.connect(cx);
        })
    });
    until(cx, "no choice", |cx| {
        cx.debug_bounds(choice(0)).is_none() && cx.debug_bounds(choice(1)).is_none()
    });
    drop(nodes);
    for root in roots {
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[gpui::test]
fn the_second_device_goes_offline_and_the_first_is_a_click_away(cx: &mut TestAppContext) {
    one_of_two_goes_offline(cx, "files-offline-second", false);
}

#[gpui::test]
fn the_first_device_goes_offline_and_the_second_is_a_click_away(cx: &mut TestAppContext) {
    one_of_two_goes_offline(cx, "files-offline-first", true);
}

/// A file read before its device went offline stays to be read, also left
/// and come back to; one not read yet says why, and shows once it is back.
#[gpui::test]
fn files_of_a_device_gone_offline_stay_as_last_read(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-offline-read");
    for name in ["one.txt", "two.txt", "three.txt"] {
        std::fs::write(root.join(name), format!("text of {name}\n")).unwrap();
    }
    let running = start(root.clone());
    let door = Door::to(&running.url);
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = door.url.clone();
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], Some(url), None, w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    for name in ["one.txt", "two.txt"] {
        let row = leak(format!("file-row-{name}"));
        tree(cx, row);
        // In a tab that stays.
        let path = key_of(&running, &root, name).1;
        page.update_in(cx, |p, w, cx| p.open(p.here(path), w, cx));
        until(cx, "its text", |cx| {
            text_of(cx, &page) == format!("text of {name}\n")
        });
    }
    door.set(Way::Shut);
    until(cx, "kept here", |cx| {
        cx.debug_bounds("files-kept-here").is_some()
    });
    page.update_in(cx, |p, w, cx| {
        p.show_tab(key_of(&running, &root, "one.txt"), w, cx)
    });
    // Long enough for the read it asks for to fail.
    std::thread::sleep(Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(text_of(cx, &page), "text of one.txt\n");
    assert!(cx.debug_bounds("files-failed").is_none());
    assert!(cx.debug_bounds("files-kept-here").is_some());

    click(cx, "file-row-three.txt");
    until(cx, "why it does not show", |cx| {
        page.read_with(cx, |p, _| {
            let o = p.opened.as_ref().unwrap();
            matches!(&o.show, ahjo_files_app::open::Show::Failed(why) if why.ends_with("is offline"))
        })
    });
    door.set(Way::Open);
    redial(&shell, cx);
    until(cx, "its text", |cx| {
        text_of(cx, &page) == "text of three.txt\n"
    });
    drop(running);
    std::fs::remove_dir_all(root).unwrap();
}

/// The app on two devices, each behind its door; `kept` is what Files keeps
/// from before.
fn on_two<'a>(
    cx: &'a mut TestAppContext,
    settings: &std::path::Path,
    nodes: &[Served<()>; 2],
    doors: &[Door; 2],
    kept: serde_json::Value,
) -> (
    gpui::Entity<ahjo_app_shell::Shell>,
    gpui::Entity<ahjo_files_app::FilesPage>,
    &'a mut VisualTestContext,
) {
    let mut saved =
        serde_json::json!({"node": doors[0].url, "others": [doors[1].url], "files": kept});
    for (n, name) in ["desk", "laptop"].into_iter().enumerate() {
        saved["nodes"][&nodes[n].id] = serde_json::json!({
            "name": name, "device": name, "environment": "linux", "address": doors[n].url
        });
    }
    std::fs::write(settings, saved.to_string()).unwrap();
    let settings = settings.to_owned();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (shell, cx) = cx.add_window_view(move |w, cx| {
        ahjo_app_shell::start(&[observed_files], None, Some(settings), w, cx)
    });
    let page = SEARCH_PAGE.with(|p| p.borrow().as_ref().unwrap().clone());
    (shell, page, cx)
}

/// A device upgraded past the app refuses its link and still takes a save:
/// it is not offline, and the edit is not held back until the app's own
/// update loses it (ahjo-rb77).
#[gpui::test]
fn a_device_that_refuses_the_link_still_takes_a_save(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-refused");
    std::fs::write(root.join("note.txt"), "before\n").unwrap();
    let running = start(root.clone());
    let other = start(ahjo_testkit::fresh_dir("files-refused-other"));
    let nodes = [other, running];
    let doors = [Door::to(&nodes[0].url), Door::to(&nodes[1].url)];
    let kept = serde_json::json!({});
    let (shell, page, cx) = on_two(cx, &root.join("settings.json"), &nodes, &doors, kept);
    let choice = leak(format!("files-node-{}", nodes[1].id));
    shows(cx, choice);
    click(cx, choice);
    tree(cx, "file-row-note.txt");
    click(cx, "file-row-note.txt");
    begin_edit(cx, &page, "note.txt");
    doors[1].set(Way::Shut);
    shows(cx, leak(format!("{choice}-offline")));
    doors[1].set(Way::Newer);
    redial(&shell, cx);
    shows(cx, leak(format!("{choice}-refused")));
    assert!(
        cx.debug_bounds(leak(format!("{choice}-offline"))).is_none()
            && cx.debug_bounds("files-kept-here").is_none()
    );
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "saved", |_| {
        std::fs::read_to_string(root.join("note.txt")).unwrap() == "edited"
    });
    drop(nodes);
    std::fs::remove_dir_all(root).unwrap();
}

/// Two devices with a file at the very same path: Back shows the one that
/// was read, and nothing said or done about a file reaches the other's.
#[gpui::test]
fn a_file_is_told_from_the_other_devices_at_the_same_path(cx: &mut TestAppContext) {
    let root = ahjo_testkit::fresh_dir("files-same-path");
    std::fs::write(root.join("note.txt"), "text\n").unwrap();
    std::fs::create_dir(root.join("sub")).unwrap();
    let nodes = [start(root.clone()), start(root.clone())];
    let doors = [Door::to(&nodes[0].url), Door::to(&nodes[1].url)];
    let kept = serde_json::json!({});
    let (_shell, page, cx) = on_two(cx, &root.join("settings.json"), &nodes, &doors, kept);
    for n in &nodes {
        shows(cx, leak(format!("files-node-{}", n.id)));
    }
    let [a, b] = [0, 1].map(|n| key_of(&nodes[n], &root, "note.txt"));
    let reads = |cx: &mut VisualTestContext, key: &(String, String)| {
        until(cx, "the file", |cx| {
            page.read_with(cx, |p, _| {
                let o = p.opened.as_ref().filter(|o| o.key() == *key);
                o.is_some_and(|o| o.editable()) && p.tree.node == key.0 && p.tree.writable()
            })
        });
    };
    for key in [&a, &b] {
        page.update_in(cx, |p, w, cx| p.show_tab(key.clone(), w, cx));
        reads(cx, key);
    }
    page.update_in(cx, |p, w, cx| p.travel(true, w, cx));
    reads(cx, &a);
    begin_edit(cx, &page, "note.txt");
    page.read_with(cx, |p, _| {
        assert!(p.drafts.contains_key(&a) && !p.drafts.contains_key(&b));
    });

    // The list goes to the other: what would write there is not offered
    // for the file read here, and its folder is its own device's.
    let labels = |cx: &mut VisualTestContext| {
        page.update(cx, |p, cx| {
            let rows = p.file_menu(cx);
            rows.iter().map(|r| r.label.to_string()).collect::<Vec<_>>()
        })
    };
    assert!(labels(cx).contains(&"Delete".into()));
    click(cx, leak(format!("files-node-{}", b.0)));
    until(cx, "the other's list", |cx| {
        page.read_with(cx, |p, _| p.tree.node == b.0 && p.tree.writable())
    });
    let offered = labels(cx);
    assert!(offered.contains(&"Download".into()));
    assert!(!offered.contains(&"Delete".into()) && !offered.contains(&"Rename".into()));
    page.update_in(cx, |p, w, cx| p.up(w, cx));
    page.read_with(cx, |p, _| assert_eq!(p.tree.node, a.0));
    drop(nodes);
    std::fs::remove_dir_all(root).unwrap();
}

/// Two devices whose files have the same paths, and the app on both.
struct Alike {
    root: std::path::PathBuf,
    nodes: [Served<()>; 2],
    doors: [Door; 2],
}
impl Alike {
    fn new(name: &str) -> Alike {
        let root = ahjo_testkit::fresh_dir(name);
        for file in ["note.txt", "other.txt"] {
            std::fs::write(root.join(file), "text\n").unwrap();
        }
        let nodes = [start(root.clone()), start(root.clone())];
        let doors = [Door::to(&nodes[0].url), Door::to(&nodes[1].url)];
        Alike { root, nodes, doors }
    }
    fn open<'a>(
        &self,
        cx: &'a mut TestAppContext,
    ) -> (
        gpui::Entity<ahjo_app_shell::Shell>,
        gpui::Entity<ahjo_files_app::FilesPage>,
        &'a mut VisualTestContext,
    ) {
        let settings = self.root.join("settings.json");
        let opened = on_two(
            cx,
            &settings,
            &self.nodes,
            &self.doors,
            serde_json::json!({}),
        );
        let (shell, page, cx) = opened;
        for n in &self.nodes {
            shows(cx, leak(format!("files-node-{}", n.id)));
        }
        (shell, page, cx)
    }
    fn note(&self, of: usize) -> (String, String) {
        key_of(&self.nodes[of], &self.root, "note.txt")
    }
    /// The list goes to a device by a press on its name.
    fn list(
        &self,
        of: usize,
        page: &gpui::Entity<ahjo_files_app::FilesPage>,
        cx: &mut VisualTestContext,
    ) {
        let (node, path) = self.note(of);
        click(cx, leak(format!("files-node-{node}")));
        until(cx, "its list", |cx| {
            page.read_with(cx, |p, _| {
                p.tree.node == node && p.tree.writable() && p.tree.row(&path).is_some()
            })
        });
    }
    /// A device's file is read, its list beside it.
    fn read(
        &self,
        of: usize,
        page: &gpui::Entity<ahjo_files_app::FilesPage>,
        cx: &mut VisualTestContext,
    ) {
        let key = self.note(of);
        page.update_in(cx, |p, w, cx| p.show_tab(key.clone(), w, cx));
        until(cx, "its file", |cx| {
            page.read_with(cx, |p, _| {
                let o = p.opened.as_ref().filter(|o| o.key() == key);
                o.is_some_and(|o| o.editable()) && p.tree.writable() && p.tree.row(&key.1).is_some()
            })
        });
    }
}

/// Chooses a menu's row.
fn choose(cx: &mut VisualTestContext, rows: Vec<ahjo_app_kit::menu::MenuRow>, label: &str) {
    let row = rows.into_iter().find(|r| r.label == label);
    let run = row.and_then(|r| r.run).expect(label);
    cx.update(|window, cx| run(window, cx));
    cx.run_until_parked();
}

/// A new file's name not yet given goes with the list it stood over: nothing
/// is made on either device by what is typed next.
#[gpui::test]
fn a_name_not_yet_given_ends_when_the_list_goes_to_the_other_device(cx: &mut TestAppContext) {
    let two = Alike::new("files-name-ends");
    let (_shell, page, cx) = two.open(cx);
    two.list(0, &page, cx);
    let folder = two.root.to_string_lossy().into_owned();
    let rows = page.read_with(cx, |p, _| p.new_menu(p.here(folder)));
    choose(cx, rows, "New file");
    assert!(cx.debug_bounds("files-name").is_some());
    cx.simulate_input("half");
    two.list(1, &page, cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("files-name").is_none());
    page.read_with(cx, |p, cx| {
        assert!(p.naming.is_none() && p.name_field.read(cx).text.is_empty())
    });

    // A menu still open from the first device's list makes it there, in its
    // list, once that has come.
    let folder = (two.note(0).0, two.root.to_string_lossy().into_owned());
    let rows = page.read_with(cx, |p, _| p.new_menu(folder));
    choose(cx, rows, "New file");
    shows(cx, "files-name");
    page.read_with(cx, |p, _| assert_eq!(p.tree.node, two.note(0).0));
    cx.simulate_input("made.txt");
    cx.simulate_keystrokes("enter");
    until(cx, "made", |_| two.root.join("made.txt").exists());
    assert!(two.doors[0].was_asked("/file_write ") && !two.doors[1].was_asked("/file_write "));
    drop(two.nodes);
    std::fs::remove_dir_all(two.root).unwrap();
}

/// A rename is given by the press that takes the list to the other device,
/// on its own device; one refused says so and leaves no field there.
#[gpui::test]
fn a_press_on_the_other_device_gives_the_rename_on_its_own(cx: &mut TestAppContext) {
    let two = Alike::new("files-rename-given");
    let (shell, page, cx) = two.open(cx);
    for (name, is_taken) in [("other.txt", true), ("new.txt", false)] {
        two.list(0, &page, cx);
        click(cx, "file-row-note.txt");
        page.update_in(cx, |p, w, cx| p.start_rename(w, cx));
        cx.run_until_parked();
        cx.simulate_keystrokes("ctrl-a");
        cx.simulate_input(name);
        if is_taken {
            cx.simulate_keystrokes("enter");
            until(cx, "refused", |cx| !status(&shell, cx).is_empty());
            page.read_with(cx, |p, _| assert!(p.naming.is_some()));
        }
        click(cx, leak(format!("files-node-{}", two.nodes[1].id)));
        cx.run_until_parked();
        page.read_with(cx, |p, _| {
            assert_eq!(p.tree.node, two.nodes[1].id);
            assert!(p.naming.is_none());
        });
        assert!(cx.debug_bounds("files-name").is_none());
        if !is_taken {
            until(cx, "renamed", |_| two.root.join("new.txt").exists());
        }
    }
    assert!(!two.doors[1].was_asked("/file_move "));
    drop(two.nodes);
    std::fs::remove_dir_all(two.root).unwrap();
}

/// What was begun for one device's file is done to that file, with the list
/// on the other device by then: a menu's rows, a tab's, the folder's page.
#[gpui::test]
fn what_is_begun_on_a_device_is_done_there(cx: &mut TestAppContext) {
    let two = Alike::new("files-done-there");
    let (_shell, page, cx) = two.open(cx);
    let [a, b] = [two.note(0), two.note(1)];
    let listed = |cx: &mut VisualTestContext| page.read_with(cx, |p, _| p.tree.node.clone());

    two.read(0, &page, cx);
    two.list(1, &page, cx);
    let rows = page.update(cx, |p, _| p.tab_menu(a.clone()));
    choose(cx, rows, "Show in the folders");
    assert_eq!(listed(cx), a.0);

    // Up shows the file's folder on the first press, and what it lists is
    // its own device's.
    two.list(1, &page, cx);
    page.update_in(cx, |p, w, cx| p.up(w, cx));
    page.read_with(cx, |p, _| assert_eq!(p.place.as_deref(), two.root.to_str()));
    two.list(1, &page, cx);
    shows(cx, "place-recent-note.txt");
    click(cx, "place-recent-note.txt");
    page.read_with(cx, |p, _| assert_eq!(p.opened.as_ref().unwrap().key(), a));

    two.read(0, &page, cx);
    let rows = page.update(cx, |p, cx| p.file_menu(cx));
    two.list(1, &page, cx);
    choose(cx, rows, "Delete");
    until(cx, "deleted", |_| !std::path::Path::new(&a.1).exists());
    assert!(two.doors[0].was_asked("/file_delete ") && !two.doors[1].was_asked("/file_delete "));
    assert_eq!(listed(cx), b.0);
    drop(two.nodes);
    std::fs::remove_dir_all(two.root).unwrap();
}

/// Up from a file goes to its folder while its device is offline, and that
/// is read once it is back; a file that could not be read while it was
/// offline is read when the device answers, if only to refuse the link.
#[gpui::test]
fn a_device_offline_gives_what_it_can_once_it_answers(cx: &mut TestAppContext) {
    let two = Alike::new("files-up-offline");
    let (shell, page, cx) = two.open(cx);
    two.read(0, &page, cx);
    two.list(1, &page, cx);
    two.doors[0].set(Way::Shut);
    shows(cx, leak(format!("files-node-{}-offline", two.nodes[0].id)));
    page.update_in(cx, |p, w, cx| p.up(w, cx));
    until(cx, "said to be offline", |cx| {
        page.read_with(cx, |p, _| {
            assert_eq!(p.place.as_deref(), two.root.to_str());
            matches!(&p.place_recent, Some(Err(why)) if why == "desk is offline")
        })
    });
    two.doors[0].set(Way::Open);
    redial(&shell, cx);
    shows(cx, "place-recent-note.txt");

    two.doors[0].set(Way::Shut);
    shows(cx, leak(format!("files-node-{}-offline", two.nodes[0].id)));
    let other = key_of(&two.nodes[0], &two.root, "other.txt");
    page.update_in(cx, |p, w, cx| p.open(other, w, cx));
    until(cx, "not read", |cx| {
        page.read_with(cx, |p, _| {
            matches!(
                p.opened.as_ref().unwrap().show,
                ahjo_files_app::open::Show::Failed(_)
            )
        })
    });
    two.doors[0].set(Way::Newer);
    redial(&shell, cx);
    until(cx, "read", |cx| text_of(cx, &page) == "text\n");
    page.read_with(cx, |p, _| assert!(p.tree.writable()));
    drop(two.nodes);
    std::fs::remove_dir_all(two.root).unwrap();
}

/// Started while the device last shown is away, the app has its tabs and
/// keeps them when the list goes to the other; they read once it is back.
#[gpui::test]
fn the_tabs_of_a_device_away_at_the_start_are_kept(cx: &mut TestAppContext) {
    let roots = ["a", "b"].map(|n| ahjo_testkit::fresh_dir(&format!("files-start-{n}")));
    for root in &roots {
        for name in ["note.txt", "other.txt"] {
            let text = format!("{name} in {}\n", root.display());
            std::fs::write(root.join(name), text).unwrap();
        }
    }
    let nodes = roots.clone().map(start);
    let doors = [Door::to(&nodes[0].url), Door::to(&nodes[1].url)];
    let [note, other] = ["note.txt", "other.txt"].map(|f| key_of(&nodes[1], &roots[1], f));
    let kept = serde_json::json!({
        "tree": {"node": note.0, "open": [roots[1]], "selected": note.1},
        "file": note.1, "tabs": [note.1, other.1],
    });
    doors[1].set(Way::Shut);
    let (shell, page, cx) = on_two(cx, &roots[0].join("settings.json"), &nodes, &doors, kept);
    let tabs = |cx: &mut VisualTestContext| {
        page.read_with(cx, |p, _| {
            let tabs = p.tabs.open.iter().map(|t| t.key.clone());
            tabs.filter(|k| k.0 == note.0).collect::<Vec<_>>()
        })
    };
    let choice = leak(format!("files-node-{}", nodes[0].id));
    shows(cx, choice);
    shows(cx, leak(format!("files-node-{}-offline", nodes[1].id)));
    click(cx, choice);
    tree(cx, "file-row-note.txt");
    click(cx, "file-row-note.txt");
    until(cx, "the other's file", |cx| {
        text_of(cx, &page).contains(roots[0].to_str().unwrap())
    });
    assert_eq!(tabs(cx), [note.clone(), other.clone()]);
    page.update_in(cx, |p, w, cx| p.show_tab(note.clone(), w, cx));
    doors[1].set(Way::Open);
    redial(&shell, cx);
    until(cx, "its own file", |cx| {
        text_of(cx, &page).contains(roots[1].to_str().unwrap())
    });
    assert_eq!(tabs(cx), [note.clone(), other.clone()]);
    drop(nodes);
    for root in roots {
        std::fs::remove_dir_all(root).unwrap();
    }
}
