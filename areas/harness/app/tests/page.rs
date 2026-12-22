//! The Harness page reads an isolated node and offers its tool details.
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::{Ask, Host};
use ahjo_testkit::app::{Served, Started, serve, until};
use ahjo_testkit::{fresh_dir, node::Node, sessions};
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use std::path::PathBuf;
use std::time::Duration;

struct Fixture {
    home: PathBuf,
}
fn start() -> Served<Fixture> {
    serve(move || async move {
        let home = fresh_dir("ahjo-harness-page-home");
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::write(home.join(".claude/CLAUDE.md"), "# Mine\n\nBe brief.\n").unwrap();
        std::fs::create_dir_all(home.join("proj/.git")).unwrap();
        std::fs::write(home.join("proj/.git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(home.join("proj/AGENTS.md"), "# Project\n").unwrap();
        let config = format!("[harness]\nhome = {:?}\npath = []\n", home);
        let node = Node::start(&[sessions::LISTING, ahjo_harness::LISTING], &config)
            .await
            .unwrap();
        Started::new(node, Fixture { home: home.clone() }).then(move || {
            std::fs::remove_dir_all(home).unwrap();
        })
    })
}
#[gpui::test]
fn skills_and_agent_views_remain_accessible(cx: &mut TestAppContext) {
    let running = start();
    let settings = fresh_dir("ahjo-harness-page-settings");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let path = settings.join("app.json");
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_harness_app::build],
            Some(url),
            Some(path),
            window,
            cx,
        )
    });
    until(cx, "the node connection", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    let at = cx.debug_bounds("harness-sub-skills").unwrap().center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, "the reported tool", |cx| {
        cx.debug_bounds("agents-tool-claude").is_some()
    });
    let at = cx.debug_bounds("agents-tool-claude").unwrap().center();
    cx.simulate_click(at, Modifiers::none());
    let at = cx.debug_bounds("harness-sub-agent").unwrap().center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, "the agent folder", |cx| {
        cx.debug_bounds("shape-folder").is_some()
    });
    assert!(cx.debug_bounds("harness-sub-roles").is_none());
    std::fs::remove_dir_all(settings).unwrap();
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    until(cx, selector, |cx| cx.debug_bounds(selector).is_some());
    let at = cx.debug_bounds(selector).unwrap().center();
    cx.simulate_click(at, Modifiers::none());
}

#[gpui::test]
fn agent_view_reads_a_folder_and_saves_an_instruction_in_place(cx: &mut TestAppContext) {
    let running = start();
    let settings = fresh_dir("ahjo-harness-page-shape");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let path = settings.join("app.json");
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_harness_app::build],
            Some(url),
            Some(path),
            window,
            cx,
        )
    });
    until(cx, "the node connection", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    click(cx, "shape-folder");
    cx.simulate_input(&running.home.join("proj").to_string_lossy());
    cx.simulate_keystrokes("enter");
    // The user's own file first, then the project's.
    until(cx, "the instructions", |cx| {
        cx.debug_bounds("shape-instruction-1").is_some()
    });
    assert!(cx.debug_bounds("shape-tokens").is_some());
    click(cx, "shape-instruction-0");
    click(cx, "shape-edit");
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("Say why.\n");
    click(cx, "shape-save");
    let mine = running.home.join(".claude/CLAUDE.md");
    until(cx, "the edit on disk", |_| {
        std::fs::read_to_string(&mine).is_ok_and(|s| s.ends_with("Be brief.\nSay why.\n"))
    });
    // The node writes the file before the page has its answer, and until it
    // does the page is still editing and refuses another pick.
    until(cx, "the editor closed", |cx| {
        cx.debug_bounds("shape-edit").is_some()
    });
    // A hook added in place lands in the user's settings.
    click(cx, "shape-hook-add");
    click(cx, "shape-hook-field-Run");
    cx.simulate_input("echo started");
    click(cx, "shape-hook-save");
    let settings_file = running.home.join(".claude/settings.json");
    until(cx, "the hook on disk", |_| {
        std::fs::read_to_string(&settings_file).is_ok_and(|s| s.contains("echo started"))
    });
    let closed = |cx: &mut VisualTestContext, what: &str| {
        until(cx, what, |cx| cx.debug_bounds("shape-hook-save").is_none());
    };
    closed(cx, "the new hook's form");
    // One whose command is not shown keeps it when it is saved untouched.
    let secret =
        r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"curl -u me:wren x"}]}]}}"#;
    std::fs::write(&settings_file, secret).unwrap();
    click(cx, "shape-refresh");
    click(cx, "shape-hook-Stop-0-0");
    click(cx, "shape-hook-field-Timeout");
    cx.simulate_input("7");
    click(cx, "shape-hook-save");
    until(cx, "the timeout on disk", |_| {
        std::fs::read_to_string(&settings_file).is_ok_and(|s| s.contains("\"timeout\": 7"))
    });
    let saved = std::fs::read_to_string(&settings_file).unwrap();
    assert!(saved.contains("curl -u me:wren x"), "{saved}");
    closed(cx, "the form after a save");
    // Open while its command changes to another that is not shown, it keeps
    // that one; open while another hook takes its place, it closes.
    // A second hook, on another event each time, tells that the page has read
    // the file again.
    let file = settings_file.clone();
    let reload = |cx: &mut VisualTestContext, matcher: &str, run: &str, second: &'static str| {
        let hook = |run: &str| serde_json::json!({"type": "command", "command": run});
        let event = second.split('-').nth(2).unwrap();
        let hooks = serde_json::json!({
            "Stop": [{"matcher": matcher, "hooks": [hook(run)]}],
            event: [{"hooks": [hook("x")]}],
        });
        let text = serde_json::json!({"hooks": hooks}).to_string();
        std::fs::write(&file, text).unwrap();
        click(cx, "shape-refresh");
        until(cx, second, |cx| cx.debug_bounds(second).is_some());
    };
    reload(cx, "", "curl -u me:wren x", "shape-hook-PreCompact-0-0");
    click(cx, "shape-hook-Stop-0-0");
    reload(cx, "", "curl -u me:robin x", "shape-hook-SessionEnd-0-0");
    click(cx, "shape-hook-field-Timeout");
    cx.simulate_input("8");
    click(cx, "shape-hook-save");
    until(cx, "the second timeout on disk", |_| {
        std::fs::read_to_string(&settings_file)
            .is_ok_and(|s| s.contains("\"timeout\": 8") && s.contains("me:robin"))
    });
    closed(cx, "the form after its save");
    click(cx, "shape-hook-Stop-0-0");
    until(cx, "the hook open", |cx| {
        cx.debug_bounds("shape-hook-save").is_some()
    });
    reload(
        cx,
        "Bash",
        "curl -u me:robin x",
        "shape-hook-SubagentStop-0-0",
    );
    closed(cx, "the hook whose place another took");
    // The folder is remembered for the next start.
    until(cx, "the folder kept in app.json", |cx| {
        cx.executor().advance_clock(Duration::from_millis(300));
        std::fs::read_to_string(settings.join("app.json")).is_ok_and(|s| s.contains("proj"))
    });
    std::fs::remove_dir_all(settings).unwrap();
}

#[gpui::test]
fn a_reveal_of_an_agent_opens_its_folder_by_its_harness(cx: &mut TestAppContext) {
    let running = start();
    let settings = fresh_dir("ahjo-harness-page-reveal");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let path = settings.join("app.json");
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_harness_app::build],
            Some(url),
            Some(path),
            window,
            cx,
        )
    });
    until(cx, "the node connection", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    // The user is on another subpage when Sessions asks.
    click(cx, "harness-sub-skills");
    let node = shell.read_with(cx, |s, cx| s.hub().read(cx).live_nodes()[0].id.clone());
    let sessions = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("sessions", &[]));
    let proj = running.home.join("proj").to_string_lossy().into_owned();
    let ask = Ask::Reveal {
        what: "agent".into(),
        id: proj.clone(),
        node: Some(node),
        part: Some("codex".into()),
        beside: false,
    };
    cx.update(|_, cx| sessions.ask(ask, cx)).unwrap();
    // Codex reads only the project's AGENTS.md; Claude Code would read
    // the user's CLAUDE.md first.
    until(cx, "the Codex instructions", |cx| {
        cx.debug_bounds("shape-instruction-0").is_some()
    });
    assert!(cx.debug_bounds("shape-instruction-1").is_none());
    until(cx, "the folder and harness kept", |cx| {
        cx.executor().advance_clock(Duration::from_millis(300));
        std::fs::read_to_string(settings.join("app.json"))
            .is_ok_and(|s| s.contains(&proj) && s.contains("\"codex\""))
    });
    std::fs::remove_dir_all(settings).unwrap();
}

#[gpui::test]
fn the_reader_follows_a_switch_of_harness(cx: &mut TestAppContext) {
    let running = start();
    let settings = fresh_dir("ahjo-harness-page-switch");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let url = running.url.clone();
    let path = settings.join("app.json");
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_harness_app::build],
            Some(url),
            Some(path),
            window,
            cx,
        )
    });
    until(cx, "the node connection", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    let opened = |path: PathBuf| -> &'static str {
        Box::leak(format!("shape-open-{}", path.to_string_lossy()).into_boxed_str())
    };
    let mine = opened(running.home.join(".claude/CLAUDE.md"));
    let project = opened(running.home.join("proj/AGENTS.md"));
    click(cx, "shape-folder");
    cx.simulate_input(&running.home.join("proj").to_string_lossy());
    cx.simulate_keystrokes("enter");
    // Claude Code's own file, which Codex does not read, is opened.
    click(cx, "shape-instruction-0");
    until(cx, "the user's CLAUDE.md open", |cx| {
        cx.debug_bounds(mine).is_some()
    });
    click(cx, "shape-harness-codex");
    until(cx, "Codex's file open instead", |cx| {
        cx.debug_bounds(project).is_some()
    });
    assert!(cx.debug_bounds(mine).is_none());
    // A file both harnesses read stays open across the switch back.
    click(cx, "shape-harness-claude");
    until(cx, "Claude Code's instructions", |cx| {
        cx.debug_bounds("shape-instruction-1").is_some()
    });
    assert!(cx.debug_bounds(project).is_some());
    std::fs::remove_dir_all(settings).unwrap();
}
