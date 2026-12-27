//! View control end to end: `ahjo view show`, `open` and `send`, and
//! `ahjo setting list` and `edit`, against a
//! testkit node, with the headless shell connected to it showing two toy
//! pages defined here.

use ahjo_app_kit::frame::NOTICE_SHOWN;
use ahjo_app_kit::widgets::code::Code;
use ahjo_app_kit::widgets::field::{self, TextField};
use ahjo_app_kit::{Answers, Ask, Host, Mounted, Page, Setting, mount};
use gpui::{Context, Entity, Focusable, TestAppContext, Window, div, prelude::*};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant, SystemTime};

thread_local! {
    static REVEALED: RefCell<Vec<Ask>> = const { RefCell::new(vec![]) };
    /// How often Files heard one of its settings change.
    static CHANGED: Cell<usize> = const { Cell::new(0) };
    static WRITES: RefCell<Option<(Entity<TextField>, Entity<Code>)>> =
        const { RefCell::new(None) };
}

/// Shown first.
struct Other;

impl Page for Other {
    const ID: &'static str = "other";
    const TITLE: &'static str = "Other";
}

impl Render for Other {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// A page with a field and an editor to type in.
struct Writes {
    field: Entity<TextField>,
    code: Entity<Code>,
}

impl Page for Writes {
    const ID: &'static str = "writes";
    const TITLE: &'static str = "Writes";
}

impl Render for Writes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.field.clone())
            .child(div().flex_1().child(self.code.clone()))
    }
}

/// Answers reveals of paths and sends, keeping what it was asked.
struct Files;

impl Page for Files {
    const ID: &'static str = "files";
    const TITLE: &'static str = "Files";
    const ANSWERS: &'static [Answers] = &[Answers::Reveal("path"), Answers::Send];
    const SETTINGS: &'static [Setting] = &[
        Setting::toggle("hidden", "Hidden files", false),
        Setting::number("size", "Text size", 14., (10., 20., 2.)),
        Setting::text("folder", "Download folder", ""),
    ];

    fn settings_changed(&mut self, _: &mut Window, _: &mut Context<Self>) {
        CHANGED.with(|c| c.set(c.get() + 1));
    }

    fn answer(&mut self, ask: Ask, _: &'static str, _: &mut Window, _: &mut Context<Self>) {
        REVEALED.with(|r| r.borrow_mut().push(ask));
    }
}

impl Render for Files {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Never shown: answers reveals of plugins beside, in the panel.
struct Beside;

impl Page for Beside {
    const ID: &'static str = "beside";
    const TITLE: &'static str = "Beside";
    const TAB: bool = false;
    const ANSWERS: &'static [Answers] = &[Answers::Reveal("plugin")];

    fn answer(&mut self, ask: Ask, _: &'static str, _: &mut Window, _: &mut Context<Self>) {
        REVEALED.with(|r| r.borrow_mut().push(ask));
    }
}

impl Render for Beside {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn beside(host: Host, window: &mut Window, cx: &mut gpui::App) -> Mounted {
    mount(host, window, cx, |_, _, _| Beside)
}

fn writes(host: Host, window: &mut Window, cx: &mut gpui::App) -> Mounted {
    mount(host, window, cx, |_, _, cx| {
        let field = cx.new(|cx| TextField::new(cx, ""));
        let code = cx.new(Code::new);
        WRITES.with(|w| *w.borrow_mut() = Some((field.clone(), code.clone())));
        Writes { field, code }
    })
}

fn other(host: Host, window: &mut Window, cx: &mut gpui::App) -> Mounted {
    mount(host, window, cx, |_, _, _| Other)
}

fn files(host: Host, window: &mut Window, cx: &mut gpui::App) -> Mounted {
    mount(host, window, cx, |_, _, _| Files)
}

/// `ahjo view <args> --json` against `url` ([`run`]).
fn ahjo(
    rt: &tokio::runtime::Runtime,
    cx: &mut gpui::VisualTestContext,
    url: &str,
    args: &[&str],
) -> (i32, Value) {
    run(rt, cx, url, "view", args)
}

/// `ahjo <noun> <args> --json` against `url`, run on `rt` while the app
/// runs: its exit code and what it printed.
fn run(
    rt: &tokio::runtime::Runtime,
    cx: &mut gpui::VisualTestContext,
    url: &str,
    noun: &'static str,
    args: &[&str],
) -> (i32, Value) {
    let mut args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
    args.extend(["--json".into(), "--node".into(), url.into()]);
    let running = rt.spawn(async move {
        let mut out = Vec::new();
        let code = ahjo_node_kit::cli::run(noun, &args, &mut out)
            .await
            .expect("the command runs");
        (code, serde_json::from_slice(&out).unwrap_or(Value::Null))
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !running.is_finished() {
        cx.run_until_parked();
        assert!(Instant::now() < deadline, "ahjo {noun} did not finish");
        std::thread::sleep(Duration::from_millis(10));
    }
    rt.block_on(running).expect("the command's task")
}

/// What `asking` answers, awaited on `rt` while the app runs.
fn while_the_app_runs<T>(
    rt: &tokio::runtime::Runtime,
    cx: &mut gpui::VisualTestContext,
    asking: impl Future<Output = T>,
) -> T {
    let mut asking = std::pin::pin!(asking);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let moment = Duration::from_millis(10);
        let answer = rt.block_on(async { tokio::time::timeout(moment, asking.as_mut()).await });
        if let Ok(answer) = answer {
            return answer;
        }
        assert!(Instant::now() < deadline, "the node did not answer");
        cx.run_until_parked();
    }
}

#[gpui::test]
fn an_agent_opens_a_page_and_a_path_on_it_in_the_app(cx: &mut TestAppContext) {
    let rt = tokio::runtime::Runtime::new().expect("a runtime");
    let node = rt
        .block_on(ahjo_testkit::node::Node::start(&[], ""))
        .expect("the node starts");
    let url = node.url();
    let settings = ahjo_testkit::fresh_dir("ahjo-app-view").join("app.json");
    // The node, the link and the command run on their own threads.
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let dial = url.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[other, files, beside], Some(dial), Some(path), window, cx)
    });

    // The app says what it shows once its link opens.
    let deadline = Instant::now() + Duration::from_secs(10);
    let shown = loop {
        let (code, shown) = ahjo(&rt, cx, &url, &["show"]);
        assert_eq!(code, 0);
        if shown != json!({"apps": []}) {
            break shown;
        }
        assert!(
            Instant::now() < deadline,
            "the app never said what it shows"
        );
        std::thread::sleep(Duration::from_millis(50));
    };
    assert_eq!(shown["apps"][0]["page"], "other");

    // Opened by an agent: the page comes forward and is asked to reveal
    // the path.
    let (code, opened) = ahjo(
        &rt,
        cx,
        &url,
        &["open", "--page", "files", "--path", "/tmp/x"],
    );
    assert_eq!(code, 0);
    assert_eq!(opened, json!({ "page": "files" }));
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("files"));
    let revealed = REVEALED.with(|r| r.borrow().clone());
    assert!(
        matches!(
            revealed.as_slice(),
            [Ask::Reveal { what, id, .. }] if what == "path" && id == "/tmp/x"
        ),
        "{revealed:?}"
    );

    // Another app's Send, through the node: the page that sends comes
    // forward holding the text.
    REVEALED.with(|r| r.borrow_mut().clear());
    let (code, _) = ahjo(&rt, cx, &url, &["open", "--page", "other"]);
    assert_eq!(code, 0);
    let (code, sent) = ahjo(&rt, cx, &url, &["send", "--text", "brain page a.md"]);
    assert_eq!(code, 0);
    assert_eq!(sent, json!({ "page": "files" }));
    let asked = REVEALED.with(|r| r.borrow().clone());
    assert_eq!(
        asked,
        [Ask::Send {
            reference: "brain page a.md".into(),
            target: None
        }]
    );

    // A page without a tab is not shown: it reveals its thing beside the
    // page that shows, and takes nothing else.
    REVEALED.with(|r| r.borrow_mut().clear());
    let (code, opened) = ahjo(
        &rt,
        cx,
        &url,
        &["open", "--page", "beside", "--plugin", "totem"],
    );
    assert_eq!(code, 0);
    assert_eq!(opened, json!({ "page": "files" }));
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("files"));
    let revealed = REVEALED.with(|r| r.borrow().clone());
    assert!(
        matches!(
            revealed.as_slice(),
            [Ask::Reveal { what, id, beside: true, .. }] if what == "plugin" && id == "totem"
        ),
        "{revealed:?}"
    );
    let (code, _) = ahjo(&rt, cx, &url, &["open", "--page", "beside"]);
    assert_eq!(code, 1, "a page without a tab is never shown itself");

    // An agent revealing the theme setting: the picker opens beside the
    // theme's control as the settings page draws it, wherever the
    // pointer is.
    cx.simulate_mouse_move(
        gpui::point(gpui::px(5.), gpui::px(700.)),
        None,
        gpui::Modifiers::none(),
    );
    let (code, opened) = ahjo(
        &rt,
        cx,
        &url,
        &["open", "--page", "settings", "--setting", "theme"],
    );
    assert_eq!(code, 0);
    assert_eq!(opened, json!({ "page": "settings" }));
    let deadline = Instant::now() + Duration::from_secs(10);
    while cx.debug_bounds("theme-picker").is_none() {
        assert!(Instant::now() < deadline, "the picker never opened");
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    let control = cx
        .debug_bounds("setting-app-theme")
        .expect("the theme's control");
    let picker = cx.debug_bounds("popup").expect("the picker's popup");
    assert!(
        (picker.top() - control.bottom()).abs() <= gpui::px(1.)
            && (picker.left() - control.left()).abs() < gpui::px(2.),
        "{picker:?} under {control:?}"
    );

    rt.block_on(node.stop());
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// While the user types in a field or an editor, a command that names
/// another page leaves them there and offers it on the status line; their
/// press opens it. Once those words went, the page's name has a mark until
/// a press there has gone to each thing offered. An editor that is only
/// read gives way.
#[gpui::test]
fn a_command_offers_a_page_while_the_user_types_on_another(cx: &mut TestAppContext) {
    let rt = tokio::runtime::Runtime::new().expect("a runtime");
    let node = rt
        .block_on(ahjo_testkit::node::Node::start(&[], ""))
        .expect("the node starts");
    let url = node.url();
    let settings = ahjo_testkit::fresh_dir("ahjo-app-typing").join("app.json");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (path, dial) = (settings.clone(), url.clone());
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[writes, files], Some(dial), Some(path), window, cx)
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while ahjo(&rt, cx, &url, &["show"]).1 == json!({"apps": []}) {
        assert!(Instant::now() < deadline, "the app never connected");
        std::thread::sleep(Duration::from_millis(50));
    }
    let (field, code) = WRITES.with(|w| w.borrow().clone()).expect("the page");
    let open_files = ["open", "--page", "files", "--path", "/tmp/x"];

    cx.update(|window, cx| field::focus(&field, window, cx));
    cx.run_until_parked();
    cx.simulate_input("half a ");
    let (exit, opened) = ahjo(&rt, cx, &url, &open_files);
    assert_eq!((exit, opened), (0, json!({ "page": "writes" })));
    // An agent's Send waits beside the page, which stays too.
    let (exit, sent) = ahjo(&rt, cx, &url, &["send", "--text", "brain page a.md"]);
    assert_eq!((exit, sent), (0, json!({ "page": "writes" })));
    cx.simulate_input("line");
    assert_eq!(field.read_with(cx, |f, _| f.text.clone()), "half a line");
    let asked = REVEALED.with(|r| std::mem::take(&mut *r.borrow_mut()));
    assert!(matches!(asked.as_slice(), [Ask::Send { .. }]), "{asked:?}");

    // The user's press opens it, with what the command named. The words
    // are as new as the press, however slow this machine is.
    let said_at = |cx: &mut gpui::VisualTestContext, at: SystemTime| {
        shell.update(cx, |s, cx| {
            let frame = s.hub().read(cx).frame.clone();
            frame.update(cx, |f, cx| {
                f.status.as_mut().expect("it is said").at = at;
                cx.notify();
            })
        });
        cx.run_until_parked();
    };
    assert!(cx.debug_bounds("offered-files").is_some());
    said_at(cx, SystemTime::now());
    ahjo_testkit::app::click(cx, "status-action");
    cx.run_until_parked();
    assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("files"));
    let asked = REVEALED.with(|r| std::mem::take(&mut *r.borrow_mut()));
    assert!(
        matches!(asked.as_slice(), [Ask::Reveal { id, .. }] if id == "/tmp/x"),
        "{asked:?}"
    );

    assert!(cx.debug_bounds("offered-files").is_none(), "gone to");

    // Two offered, whose words went: each press on the page's name goes to
    // the next.
    shell.update_in(cx, |s, window, cx| s.show_id("writes", window, cx));
    cx.update(|window, cx| field::focus(&field, window, cx));
    cx.run_until_parked();
    for path in ["/tmp/y", "/tmp/z", "/tmp/y"] {
        let open = ["open", "--page", "files", "--path", path];
        let (exit, opened) = ahjo(&rt, cx, &url, &open);
        assert_eq!((exit, opened), (0, json!({ "page": "writes" })));
    }
    said_at(cx, SystemTime::now() - NOTICE_SHOWN);
    assert!(cx.debug_bounds("status-action").is_none());
    for (path, waits) in [("/tmp/y", true), ("/tmp/z", false)] {
        ahjo_testkit::app::click(cx, "tab-files");
        cx.run_until_parked();
        assert_eq!(shell.read_with(cx, |s, _| s.shown_page()), Some("files"));
        let asked = REVEALED.with(|r| std::mem::take(&mut *r.borrow_mut()));
        assert!(
            matches!(asked.as_slice(), [Ask::Reveal { id, .. }] if id == path),
            "{asked:?}"
        );
        assert_eq!(cx.debug_bounds("offered-files").is_some(), waits);
    }

    // The same in an editor while it is edited, not while it is read.
    for (is_edited, shows) in [(true, "writes"), (false, "files")] {
        shell.update_in(cx, |s, window, cx| s.show_id("writes", window, cx));
        cx.update(|window, cx| {
            code.update(cx, |c, cx| c.edit(is_edited, window, cx));
            let focus = code.focus_handle(cx);
            window.focus(&focus, cx);
        });
        cx.run_until_parked();
        let (exit, opened) = ahjo(&rt, cx, &url, &open_files);
        assert_eq!((exit, opened), (0, json!({ "page": shows })), "{is_edited}");
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("offered-files").is_some(), is_edited);
    }

    rt.block_on(node.stop());
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}

/// An agent reads the app's settings and changes them as the Settings page
/// does: each applies at once and is kept, its page hears it, and what the
/// setting does not take is refused with what it does.
#[gpui::test]
fn an_agent_changes_the_apps_settings(cx: &mut TestAppContext) {
    let rt = tokio::runtime::Runtime::new().expect("a runtime");
    let node = rt
        .block_on(ahjo_testkit::node::Node::start(&[], ""))
        .expect("the node starts");
    let url = node.url();
    let settings = ahjo_testkit::fresh_dir("ahjo-app-settings").join("app.json");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let path = settings.clone();
    let dial = url.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[other, files, beside], Some(dial), Some(path), window, cx)
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while ahjo(&rt, cx, &url, &["show"]).1 == json!({"apps": []}) {
        assert!(Instant::now() < deadline, "the app never connected");
        std::thread::sleep(Duration::from_millis(50));
    }

    let (code, listed) = run(&rt, cx, &url, "setting", &["list"]);
    assert_eq!(code, 0);
    let listed = listed["apps"][0]["settings"].as_array().unwrap().clone();
    let named = |name: &str| {
        let found = listed.iter().find(|s| s["setting"] == name);
        found
            .unwrap_or_else(|| panic!("no {name} in {listed:?}"))
            .clone()
    };
    assert_eq!(named("app.theme")["value"], "night");
    let themes = named("app.theme")["choices"].clone();
    assert!(themes.as_array().unwrap().contains(&json!("saga")));
    assert_eq!(
        named("files.size"),
        json!({ "setting": "files.size", "label": "Text size", "value": 14.0,
            "min": 10.0, "max": 20.0, "step": 2.0 })
    );

    // By its full name, by its key where one setting has it, by its label.
    for (setting, value, name, now) in [
        ("app.theme", "saga", "app.theme", json!("saga")),
        ("theme", "Dracula", "app.theme", json!("dracula")),
        ("app.size", "110", "app.size", json!(110)),
        ("Hidden files", "on", "files.hidden", json!(true)),
        ("files.size", "16", "files.size", json!(16.0)),
        ("folder", "/tmp/kept", "files.folder", json!("/tmp/kept")),
    ] {
        let (code, changed) = run(&rt, cx, &url, "setting", &["edit", setting, value]);
        assert_eq!(code, 0, "{setting}: {changed}");
        assert_eq!(changed["setting"], name);
        assert_eq!(changed["value"], now, "{setting}");
    }
    assert_eq!(CHANGED.with(Cell::get), 3, "Files heard each of its own");
    let theme = cx.update(|_, cx| ahjo_app_kit::theme::theme(cx).direction);
    assert_eq!(theme.key(), "dracula");
    assert_eq!(
        shell.read_with(cx, |s, _| s.shown_page()),
        Some("other"),
        "no page came forward"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        // Saving waits a moment on the app's clock.
        cx.executor().advance_clock(Duration::from_millis(300));
        cx.run_until_parked();
        let kept = std::fs::read_to_string(&settings).unwrap_or_default();
        let kept: Value = serde_json::from_str(&kept).unwrap_or_default();
        if kept["theme"] == "dracula"
            && kept["size"] == 110
            && kept.to_string().contains("/tmp/kept")
        {
            break;
        }
        assert!(Instant::now() < deadline, "not kept: {kept}");
        std::thread::sleep(Duration::from_millis(20));
    }

    // A refusal says what is taken instead.
    for (setting, value, says) in [
        ("theme", "beige", "one of night, saga"),
        ("app.size", "300", "from 75 to 200 in steps of 5"),
        ("files.size", "15", "from 10 to 20 in steps of 2"),
        ("files.hidden", "maybe", "on or off"),
        ("size", "110", "app.size or files.size"),
        ("nothing", "on", "its settings are app.theme"),
        // It would cut the app off from this node.
        ("app.node", "http://127.0.0.1:1", "Settings page only"),
    ] {
        let asking = node.call(
            "setting_edit",
            json!({ "setting": setting, "value": value }),
        );
        let refused = while_the_app_runs(&rt, cx, asking).expect_err(setting);
        assert_eq!(refused.code, "view_refused");
        assert!(refused.message.contains(says), "{setting}: {refused}");
    }

    // The Settings page shows a change made while it is open, and a field
    // being typed in keeps the draft when another setting changes.
    let (code, _) = ahjo(
        &rt,
        cx,
        &url,
        &["open", "--page", "settings", "--setting", "folder"],
    );
    assert_eq!(code, 0);
    let seen = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while cx.debug_bounds(selector).is_none() {
            assert!(Instant::now() < deadline, "{selector} never showed");
            cx.run_until_parked();
            std::thread::sleep(Duration::from_millis(10));
        }
        cx.debug_bounds(selector).unwrap()
    };
    seen(cx, "setting-files-folder:/tmp/kept");
    let (code, _) = run(&rt, cx, &url, "setting", &["edit", "folder", "/tmp/new"]);
    assert_eq!(code, 0);
    seen(cx, "setting-files-folder:/tmp/new");
    ahjo_testkit::app::click(cx, "setting-files-folder:/tmp/new");
    cx.simulate_keystrokes("end");
    cx.simulate_input("er");
    seen(cx, "setting-files-folder:/tmp/newer");
    let (code, _) = run(&rt, cx, &url, "setting", &["edit", "theme", "nord"]);
    assert_eq!(code, 0);
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("setting-files-folder:/tmp/newer").is_some(),
        "the draft stays"
    );
    let (_, after) = run(&rt, cx, &url, "setting", &["list"]);
    let after = after["apps"][0]["settings"].to_string();
    assert!(
        after.contains(r#""value":"nord""#) && !after.contains(r#""value":"beige""#),
        "{after}"
    );

    rt.block_on(node.stop());
    let _ = std::fs::remove_dir_all(settings.parent().expect("its folder"));
}
