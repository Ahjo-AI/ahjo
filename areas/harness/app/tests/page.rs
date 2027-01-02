//! The Harness page reads an isolated node and offers its tool details.
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::{Ask, Host};
use ahjo_testkit::app::{self, Door, Served, Started, Way, bounds, serve, until};
use ahjo_testkit::{fresh_dir, node::Node, sessions};
use gpui::{Modifiers, TestAppContext, VisualTestContext, px, size};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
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
    let window = cx.update(|window, _| window.viewport_size());
    assert!(
        at.x < window.width && at.y < window.height,
        "{selector} at {at:?} is outside the window, {window:?}"
    );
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
    assert!(cx.debug_bounds("shape-tokens-note").is_some());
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
    // One that is saved with its command untouched keeps it.
    let written =
        r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"curl -u me:wren x"}]}]}}"#;
    std::fs::write(&settings_file, written).unwrap();
    click(cx, "shape-refresh");
    click(cx, "shape-hook-~/.claude/settings.json-Stop-0-0");
    click(cx, "shape-hook-field-Timeout");
    cx.simulate_input("7");
    click(cx, "shape-hook-save");
    until(cx, "the timeout on disk", |_| {
        std::fs::read_to_string(&settings_file).is_ok_and(|s| s.contains("\"timeout\": 7"))
    });
    let saved = std::fs::read_to_string(&settings_file).unwrap();
    assert!(saved.contains("curl -u me:wren x"), "{saved}");
    closed(cx, "the form after a save");
    // Open while another hook takes its place, it closes.
    // A second hook, on another event each time, tells that the page has read
    // the file again.
    let file = settings_file.clone();
    let reload = |cx: &mut VisualTestContext, matcher: &str, run: &str, second: &'static str| {
        let hook = |run: &str| serde_json::json!({"type": "command", "command": run});
        let event = second.split('-').nth(3).unwrap();
        let hooks = serde_json::json!({
            "Stop": [{"matcher": matcher, "hooks": [hook(run)]}],
            event: [{"hooks": [hook("x")]}],
        });
        let text = serde_json::json!({"hooks": hooks}).to_string();
        std::fs::write(&file, text).unwrap();
        click(cx, "shape-refresh");
        until(cx, second, |cx| cx.debug_bounds(second).is_some());
    };
    reload(
        cx,
        "",
        "curl -u me:wren x",
        "shape-hook-~/.claude/settings.json-PreCompact-0-0",
    );
    click(cx, "shape-hook-~/.claude/settings.json-Stop-0-0");
    until(cx, "the hook open", |cx| {
        cx.debug_bounds("shape-hook-save").is_some()
    });
    reload(
        cx,
        "Bash",
        "curl -u me:robin x",
        "shape-hook-~/.claude/settings.json-SubagentStop-0-0",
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

/// The Agent subpage of a window with settings of its own, asked for the
/// project's folder.
fn on_the_project<'a>(
    running: &Served<Fixture>,
    settings: &Path,
    cx: &'a mut TestAppContext,
) -> &'a mut VisualTestContext {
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
    cx
}

/// Antigravity is only shown: the hook, the setting and the file of its
/// made-up home open to be read, and nothing on the page changes them.
#[gpui::test]
fn a_harness_that_is_only_shown_offers_no_way_to_change_it(cx: &mut TestAppContext) {
    let running = start();
    let gemini = running.home.join(".gemini");
    std::fs::create_dir_all(gemini.join("config")).unwrap();
    std::fs::create_dir_all(gemini.join("antigravity-cli")).unwrap();
    let mine = gemini.join("GEMINI.md");
    std::fs::write(&mine, "# Mine\nSee @[the rest](rest.txt).\n").unwrap();
    // One that is no Markdown is shown in the editor, which takes the keys.
    let rest = gemini.join("rest.txt");
    std::fs::write(&rest, "The rest.\n").unwrap();
    let hooks = r#"{"a": {"Stop": [{"type": "command", "command": "echo x"}]}}"#;
    std::fs::write(gemini.join("config/hooks.json"), hooks).unwrap();
    let model = r#"{"model": "One (High)"}"#;
    std::fs::write(gemini.join("antigravity-cli/settings.json"), model).unwrap();
    let written = || [&mine, &rest].map(|at| std::fs::metadata(at).unwrap().modified().unwrap());
    let before = written();

    let settings = fresh_dir("ahjo-harness-page-shown");
    let cx = on_the_project(&running, &settings, cx);
    // High enough for the whole page, so that nothing has to be scrolled to.
    cx.simulate_resize(size(px(1600.), px(2400.)));
    // Claude Code's page has what the other's must not.
    until(cx, "Claude Code's page", |cx| {
        cx.debug_bounds("shape-hook-add").is_some()
    });
    assert!(cx.debug_bounds("shape-setting-add").is_some());
    click(cx, "shape-harness-agy");
    let hook = "shape-hook-~/.gemini/config/hooks.json-a-Stop-0-0";
    let changes = [
        "shape-hook-add",
        &*format!("{hook}-switch").leak(),
        "shape-setting-add",
        "shape-edit",
        "shape-save",
        "shape-hook-save",
        "shape-hook-remove",
        "shape-setting-save",
        "shape-setting-unset",
    ];
    let none = |cx: &mut VisualTestContext, open: &str| {
        for change in changes {
            assert!(cx.debug_bounds(change).is_none(), "{change} with {open}");
        }
    };
    until(cx, "Antigravity's hook", |cx| {
        cx.debug_bounds(hook).is_some()
    });
    none(cx, "nothing open");
    click(cx, "shape-instruction-1");
    click(cx, "code");
    cx.simulate_input("x");
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    none(cx, "the editor open");
    // Read from the node, which a save would have reached before.
    let opened: &'static str =
        Box::leak(format!("shape-open-{}", mine.to_string_lossy()).into_boxed_str());
    click(cx, "shape-instruction-0");
    until(cx, "the user's GEMINI.md", |cx| {
        cx.debug_bounds(opened).is_some() && cx.debug_bounds("code").is_none()
    });
    none(cx, "a file open");
    for (part, shown) in [
        (hook, "shape-shown-Hook"),
        ("shape-setting-0", "shape-shown-Setting"),
    ] {
        click(cx, part);
        until(cx, shown, |cx| cx.debug_bounds(shown).is_some());
        cx.run_until_parked();
        none(cx, part);
    }
    assert_eq!(written(), before);
    std::fs::remove_dir_all(settings).unwrap();
}

/// A hook saved as it is stays as it is and where it is; a matcher and a
/// timeout that were emptied go.
#[gpui::test]
fn a_hook_keeps_what_its_form_leaves_and_loses_what_was_emptied(cx: &mut TestAppContext) {
    let running = start();
    let settings = fresh_dir("ahjo-harness-page-hooks");
    let file = running.home.join(".claude/settings.json");
    let hook = |run: &str| serde_json::json!({"type": "command", "command": run});
    let mut first = hook("first");
    // No whole number of seconds, so the form shows none.
    first["timeout"] = serde_json::json!(1.5);
    let mut second = hook("second");
    second["timeout"] = serde_json::json!(9);
    let mut third = hook("third");
    third["timeout"] = serde_json::json!(0);
    let before = serde_json::json!([
        {"matcher": " Bash ", "hooks": [first, second, third]},
    ]);
    let text = serde_json::json!({"hooks": {"PreToolUse": before}}).to_string();
    std::fs::write(&file, &text).unwrap();
    let cx = on_the_project(&running, &settings, cx);
    let saved = |cx: &mut VisualTestContext, was: &str| {
        click(cx, "shape-hook-save");
        until(cx, "the hook saved", |cx| {
            cx.debug_bounds("shape-hook-save").is_none()
                && std::fs::read_to_string(&file).unwrap() != was
        });
        let text = std::fs::read_to_string(&file).unwrap();
        let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
        (saved["hooks"]["PreToolUse"].clone(), text)
    };
    let mut last = String::new();
    for row in [
        "shape-hook-~/.claude/settings.json-PreToolUse-0-0",
        "shape-hook-~/.claude/settings.json-PreToolUse-0-2",
    ] {
        // Whole at once: the page may still be reading it after the last save.
        let next = file.with_extension("next");
        std::fs::write(&next, &text).unwrap();
        std::fs::rename(next, &file).unwrap();
        click(cx, row);
        let (hooks, now) = saved(cx, &text);
        assert_eq!(hooks, before, "{row}");
        last = now;
    }
    click(cx, "shape-hook-~/.claude/settings.json-PreToolUse-0-1");
    for field in ["shape-hook-field-Matching", "shape-hook-field-Timeout"] {
        click(cx, field);
        cx.simulate_keystrokes("ctrl-a backspace");
    }
    let (hooks, _) = saved(cx, &last);
    assert_eq!(
        hooks,
        serde_json::json!([
            {"matcher": " Bash ", "hooks": [first, third]},
            {"hooks": [hook("second")]},
        ])
    );
    std::fs::remove_dir_all(settings).unwrap();
}

/// The number is an estimate of the files the harness reads, and says so in
/// a narrow window too.
#[gpui::test]
fn the_token_estimate_follows_the_files_and_says_what_it_is(cx: &mut TestAppContext) {
    let running = start();
    let settings = fresh_dir("ahjo-harness-page-tokens");
    let cx = on_the_project(&running, &settings, cx);
    let shows = |cx: &mut VisualTestContext, tokens: &'static str| {
        until(cx, tokens, |cx| cx.debug_bounds(tokens).is_some());
    };
    // Claude Code reads the user's 18 bytes and the project's 10, Codex the
    // project's alone.
    shows(cx, "shape-tokens-~8");
    click(cx, "shape-harness-codex");
    shows(cx, "shape-tokens-~3");
    std::fs::write(running.home.join("proj/AGENTS.md"), "x".repeat(68)).unwrap();
    click(cx, "shape-refresh");
    shows(cx, "shape-tokens-~17");
    std::fs::remove_file(running.home.join("proj/AGENTS.md")).unwrap();
    click(cx, "shape-refresh");
    shows(cx, "shape-tokens-0");
    let mut heights = vec![];
    for width in [1200., 480.] {
        cx.simulate_resize(size(px(width), px(800.)));
        cx.run_until_parked();
        let number = cx.debug_bounds("shape-tokens-0").unwrap();
        let note = cx.debug_bounds("shape-tokens-note").unwrap();
        assert!(note.top() >= number.bottom(), "{width}: {note:?}");
        assert!(
            note.right() <= px(width) && note.bottom() <= px(800.),
            "{width}: {note:?}"
        );
        heights.push(number.size.height);
    }
    // Short of room, what the number counts goes on to a second line.
    assert!(heights[1] > heights[0], "{heights:?}");
    std::fs::remove_dir_all(settings).unwrap();
}

/// A hook switched on its row leaves the file being written open, words and
/// all; and a form is filled and saved from the keyboard alone.
#[gpui::test]
fn a_switched_hook_leaves_the_open_edit_and_forms_take_the_keyboard(cx: &mut TestAppContext) {
    let running = start();
    let settings = fresh_dir("ahjo-harness-page-switch");
    let file = running.home.join(".claude/settings.json");
    let mine = running.home.join(".claude/CLAUDE.md");
    let hooks = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo stop"}]}]}}"#;
    std::fs::write(&file, hooks).unwrap();
    let cx = on_the_project(&running, &settings, cx);
    let on_disk = || std::fs::read_to_string(&file).unwrap();
    click(cx, "shape-instruction-0");
    click(cx, "shape-edit");
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("Say why.");
    click(cx, "shape-hook-~/.claude/settings.json-Stop-0-0-switch");
    until(cx, "the hook switched off", |_| {
        !on_disk().contains("echo stop")
    });
    // The list read again after the switch is what used to close the file.
    until(cx, "the hook shown as off", |cx| {
        cx.debug_bounds("shape-hook-~/.claude/settings.json-Stop-0-0-off")
            .is_some()
    });
    assert!(
        cx.debug_bounds("shape-save").is_some(),
        "the file is still being edited"
    );
    click(cx, "shape-save");
    until(cx, "the words on disk", |_| {
        std::fs::read_to_string(&mine).is_ok_and(|s| s.contains("Say why."))
    });
    until(cx, "the editor closed", |cx| {
        cx.debug_bounds("shape-edit").is_some()
    });

    // Changed on disk while it is edited, the file is not written over;
    // discarding shows it as it is now, and it can be edited from there.
    click(cx, "shape-edit");
    cx.simulate_input("Lost. ");
    std::fs::write(&mine, "Theirs.\n").unwrap();
    click(cx, "shape-save");
    until(cx, "the save refused", |cx| {
        cx.debug_bounds("shape-save").is_some()
    });
    click(cx, "shape-discard");
    click(cx, "shape-edit");
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("Ours.");
    click(cx, "shape-save");
    until(cx, "both on disk", |_| {
        std::fs::read_to_string(&mine).is_ok_and(|s| s.starts_with("Theirs.\nOurs."))
    });
    until(cx, "the editor closed again", |cx| {
        cx.debug_bounds("shape-edit").is_some()
    });

    // The keyboard starts on Run.
    click(cx, "shape-hook-add");
    cx.run_until_parked();
    cx.simulate_input("echo keys");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("7");
    cx.simulate_keystrokes("shift-tab shift-tab");
    cx.simulate_input("startup");
    cx.simulate_keystrokes("enter");
    until(cx, "the hook on disk", |_| on_disk().contains("echo keys"));
    let saved: serde_json::Value = serde_json::from_str(&on_disk()).unwrap();
    assert_eq!(
        saved["hooks"]["SessionStart"],
        serde_json::json!([{"matcher": "startup", "hooks": [
            {"type": "command", "command": "echo keys", "timeout": 7},
        ]}])
    );
    until(cx, "the form closed", |cx| {
        cx.debug_bounds("shape-hook-save").is_none()
    });
    click(cx, "shape-setting-add");
    cx.run_until_parked();
    cx.simulate_input("model");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("opus");
    cx.simulate_keystrokes("enter");
    until(cx, "the setting on disk", |_| {
        serde_json::from_str::<serde_json::Value>(&on_disk()).is_ok_and(|s| s["model"] == "opus")
    });
    std::fs::remove_dir_all(settings).unwrap();
}

/// In a narrow window every harness, and Refresh, is still within reach.
#[gpui::test]
fn a_narrow_head_keeps_every_harness_in_reach(cx: &mut TestAppContext) {
    let running = start();
    let settings = fresh_dir("ahjo-harness-page-narrow");
    let cx = on_the_project(&running, &settings, cx);
    until(cx, "the folder read", |cx| {
        cx.debug_bounds("shape-refresh").is_some()
    });
    cx.simulate_resize(gpui::size(gpui::px(640.), gpui::px(900.)));
    cx.run_until_parked();
    let more = cx.debug_bounds("shape-more").expect("the menu");
    assert!(more.right() <= gpui::px(640.), "{more:?}");
    click(cx, "shape-more");
    until(cx, "what had no room", |cx| {
        cx.debug_bounds("menu-label-Refresh").is_some()
    });
    click(cx, "menu-label-Antigravity");
    // Antigravity is only shown, so its page offers no hook to add.
    until(cx, "Antigravity's page", |cx| {
        cx.debug_bounds("shape-fact-0").is_some()
    });
    std::fs::remove_dir_all(settings).unwrap();
}

/// Stands between the app and its node, and holds back what the node answers
/// to requests that have `asks` in them.
struct Late {
    url: String,
    asks: Arc<Mutex<&'static str>>,
    /// How many more to hold.
    hold: Arc<AtomicUsize>,
    /// How many were answered, and wait or waited here.
    held: Arc<AtomicUsize>,
    /// How many of those go on, the first held first.
    release: Arc<AtomicUsize>,
    /// Those held are cut off instead.
    cuts: Arc<AtomicBool>,
}

impl Late {
    fn before(node: &str, asks: &'static str) -> Self {
        use std::io::{Read, Write};
        use std::net::{Shutdown, TcpListener, TcpStream};
        let node = node.trim_start_matches("http://").to_owned();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let late = Late {
            url: format!("http://{}", listener.local_addr().unwrap()),
            asks: Arc::new(Mutex::new(asks)),
            hold: Arc::default(),
            held: Arc::default(),
            release: Arc::default(),
            cuts: Arc::default(),
        };
        let cuts = late.cuts.clone();
        let (hold, held, release) = (late.hold.clone(), late.held.clone(), late.release.clone());
        let asks = late.asks.clone();
        let taken = Arc::new(AtomicUsize::new(0));
        std::thread::spawn(move || {
            for app in listener.incoming() {
                let (Ok(mut app), Ok(mut to)) = (app, TcpStream::connect(&node)) else {
                    return;
                };
                let (mut from, mut back) = (to.try_clone().unwrap(), app.try_clone().unwrap());
                // Which of those held this connection waits for, from 1.
                let turn = Arc::new(AtomicUsize::new(0));
                let (hold, taken, turns) = (hold.clone(), taken.clone(), turn.clone());
                let asks = asks.clone();
                std::thread::spawn(move || {
                    let mut buf = [0; 16384];
                    while let Ok(n @ 1..) = app.read(&mut buf) {
                        if String::from_utf8_lossy(&buf[..n]).contains(*asks.lock().unwrap())
                            && hold
                                .try_update(SeqCst, SeqCst, |n| n.checked_sub(1))
                                .is_ok()
                        {
                            turns.store(taken.fetch_add(1, SeqCst) + 1, SeqCst);
                        }
                        if to.write_all(&buf[..n]).is_err() {
                            break;
                        }
                    }
                    let _ = to.shutdown(Shutdown::Both);
                });
                let (held, release, cuts) = (held.clone(), release.clone(), cuts.clone());
                std::thread::spawn(move || {
                    let mut buf = [0; 16384];
                    while let Ok(n @ 1..) = from.read(&mut buf) {
                        while turn.load(SeqCst) > release.load(SeqCst) {
                            held.fetch_max(turn.load(SeqCst), SeqCst);
                            if cuts.load(SeqCst) {
                                let _ = back.shutdown(Shutdown::Both);
                                return;
                            }
                            std::thread::sleep(Duration::from_millis(2));
                        }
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
}

/// Of two reads of a folder on their way at once the later one is shown.
#[gpui::test]
fn an_older_read_of_the_folder_does_not_stand_for_a_later_one(cx: &mut TestAppContext) {
    let mut running = start();
    let late = Late::before(&running.url, "harness_show_shape");
    running.url = late.url.clone();
    let settings = fresh_dir("ahjo-harness-page-late");
    let cx = on_the_project(&running, &settings, cx);
    until(cx, "the folder", |cx| {
        cx.debug_bounds("shape-tokens-~8").is_some()
    });
    late.hold.store(2, SeqCst);
    click(cx, "shape-refresh");
    until(cx, "the older answer", |_| late.held.load(SeqCst) == 1);
    std::fs::write(running.home.join("proj/AGENTS.md"), "x".repeat(68)).unwrap();
    click(cx, "shape-refresh");
    until(cx, "the later answer", |_| late.held.load(SeqCst) == 2);
    late.release.store(1, SeqCst);
    // Time for the page to take the older one, if it would.
    for _ in 0..50 {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(4));
    }
    late.release.store(2, SeqCst);
    until(cx, "what the later one saw", |cx| {
        cx.debug_bounds("shape-tokens-~22").is_some()
    });
    std::fs::remove_dir_all(settings).unwrap();
}

/// A file is saved while a hook's change is still on its way.
#[gpui::test]
fn a_file_is_saved_while_a_hook_is_being_saved(cx: &mut TestAppContext) {
    let mut running = start();
    let late = Late::before(&running.url, "harness_create_hook");
    running.url = late.url.clone();
    let settings = fresh_dir("ahjo-harness-page-both");
    let mine = running.home.join(".claude/CLAUDE.md");
    let cx = on_the_project(&running, &settings, cx);
    click(cx, "shape-hook-add");
    cx.run_until_parked();
    cx.simulate_input("echo started");
    late.hold.store(1, SeqCst);
    click(cx, "shape-hook-save");
    until(cx, "the hook's answer held", |_| {
        late.held.load(SeqCst) == 1
    });
    click(cx, "shape-instruction-0");
    click(cx, "shape-edit");
    cx.simulate_keystrokes("ctrl-end");
    cx.simulate_input("Say why.");
    cx.simulate_keystrokes("ctrl-s");
    until(cx, "the words on disk", |_| {
        std::fs::read_to_string(&mine).is_ok_and(|s| s.contains("Say why."))
    });
    late.release.store(1, SeqCst);
    until(cx, "the hook on the page", |cx| {
        cx.debug_bounds("shape-hook-~/.claude/settings.json-SessionStart-0-0")
            .is_some()
    });
    std::fs::remove_dir_all(settings).unwrap();
}

/// The same event hooked in the user's settings and in the project's: each
/// row's switch changes its own file and leaves the other's (ahjo-s3kcz).
#[gpui::test]
fn a_hooks_switch_changes_its_own_file_alone(cx: &mut TestAppContext) {
    let running = start();
    let settings = fresh_dir("ahjo-harness-page-two-files");
    let mine = running.home.join(".claude/settings.json");
    let project = running.home.join("proj/.claude/settings.json");
    std::fs::create_dir_all(project.parent().unwrap()).unwrap();
    for (file, run) in [(&mine, "echo mine"), (&project, "echo ours")] {
        let hook = serde_json::json!({"type": "command", "command": run});
        let hooks = serde_json::json!({"hooks": {"Stop": [{"hooks": [hook]}]}});
        std::fs::write(file, hooks.to_string()).unwrap();
    }
    let cx = on_the_project(&running, &settings, cx);
    let read = |file: &Path| std::fs::read_to_string(file).unwrap();
    for (row, file, run, other) in [
        ("~/.claude/settings.json", &mine, "echo mine", &project),
        ("./.claude/settings.json", &project, "echo ours", &mine),
    ] {
        let left = read(other);
        let hook = format!("shape-hook-{row}-Stop-0-0");
        for (at, on) in [(hook.clone(), false), (format!("{hook}-off"), true)] {
            app::click(cx, &format!("{at}-switch"));
            until(cx, &format!("{row} switched, on: {on}"), |_| {
                read(file).contains(run) == on
            });
            assert_eq!(read(other), left, "{row} changed the other file");
        }
        // Shown as on again, so the page has read both files since.
        until(cx, "the hook back on", |cx| bounds(cx, &hook).is_some());
    }
    std::fs::remove_dir_all(settings).unwrap();
}

/// A hook that is switched keeps its row, so a second press in the same place
/// is its own and not the next hook's (ahjo-s3kcz).
#[gpui::test]
fn a_switched_hook_stays_under_the_pointer(cx: &mut TestAppContext) {
    let running = start();
    let settings = fresh_dir("ahjo-harness-page-two-presses");
    let file = running.home.join(".claude/settings.json");
    let hook = |run: &str| serde_json::json!({"type": "command", "command": run});
    let hooks = serde_json::json!({"hooks": {"Stop": [
        {"hooks": [hook("echo one"), hook("echo two")]},
    ]}});
    std::fs::write(&file, hooks.to_string()).unwrap();
    let cx = on_the_project(&running, &settings, cx);
    let row = |at: &str| format!("shape-hook-~/.claude/settings.json-Stop-{at}");
    let at = app::held_still(cx, &format!("{}-switch", row("0-0"))).center();
    let has = |run: &str| std::fs::read_to_string(&file).unwrap().contains(run);
    // Off, its place in the file is the next one's; on again, it is last.
    for (off, mine, next) in [(true, "0-0-off", "0-0"), (false, "0-1", "0-0")] {
        cx.simulate_click(at, Modifiers::none());
        until(cx, "the folder read again", |cx| {
            bounds(cx, &row(mine)).is_some() && bounds(cx, &row(next)).is_some()
        });
        assert_eq!((has("echo one"), has("echo two")), (!off, true));
        let switch = bounds(cx, &format!("{}-switch", row(mine))).unwrap();
        assert!(switch.contains(&at), "its switch is still there");
    }
    // Pressed again before the first is answered, it is switched once.
    let switch = format!("{}-switch", row("0-1"));
    let press = app::Gesture::Click(&switch);
    app::in_one_turn(cx, &[press, app::Gesture::Click(&switch)]);
    until(cx, "it off", |cx| bounds(cx, &row("0-0-off")).is_some());
    assert!(has("echo two"));
    assert!(bounds(cx, "status-text").is_none(), "nothing failed");
    std::fs::remove_dir_all(settings).unwrap();
}

/// Three hooks run one command. The first is switched off, and the second is
/// pressed before the folder is read again, when the third stands at its place
/// in the file: that one stays as it is, and the page says why (ahjo-8n1wd).
#[gpui::test]
fn a_switch_never_changes_another_hook_that_runs_the_same(cx: &mut TestAppContext) {
    let two = on_a_laptop_of_two(cx);
    let file = two.nodes[0].home.join(".claude/settings.json");
    let group = |matcher: &str| {
        serde_json::json!({"matcher": matcher,
            "hooks": [{"type": "command", "command": "echo same"}]})
    };
    let hooks = ["Bash", "Edit", "Write"].map(group);
    let hooks = serde_json::json!({"hooks": {"PreToolUse": hooks}});
    std::fs::write(&file, hooks.to_string()).unwrap();
    click(two.cx, "shape-refresh");
    let switch = |at: &str| format!("shape-hook-~/.claude/settings.json-PreToolUse-{at}-switch");
    until(two.cx, "the hooks", |cx| {
        bounds(cx, &switch("2-0")).is_some()
    });
    let matchers = || -> Vec<String> {
        let text = std::fs::read_to_string(&file).unwrap();
        let saved: serde_json::Value = serde_json::from_str(&text).unwrap();
        let groups = saved["hooks"]["PreToolUse"].as_array().unwrap().iter();
        groups
            .map(|g| g["matcher"].as_str().unwrap().to_owned())
            .collect()
    };
    *two.late.asks.lock().unwrap() = "harness_show_shape";
    two.late.hold.store(1, SeqCst);
    app::click(two.cx, &switch("0-0"));
    until(two.cx, "the folder's reading held", |_| {
        two.late.held.load(SeqCst) == 1
    });
    assert_eq!(matchers(), ["Edit", "Write"]);
    app::click(two.cx, &switch("1-0"));
    let shell = two.shell.clone();
    until(two.cx, "why it was not switched", |cx| {
        shell.read_with(cx, |s, cx| {
            let frame = s.hub().read(cx).frame.read(cx);
            let said = frame.status_shown().map(|said| said.text.as_str());
            said.is_some_and(|said| said.starts_with("The hook was not changed: "))
        })
    });
    assert_eq!(matchers(), ["Edit", "Write"]);
    // Read again, the same row is the hook it shows.
    two.late.release.store(1, SeqCst);
    until(two.cx, "the folder read again", |cx| {
        bounds(cx, &switch("0-0")).is_some() && bounds(cx, &switch("2-0")).is_none()
    });
    app::click(two.cx, &switch("0-0"));
    until(two.cx, "the second switched off", |_| {
        matchers() == ["Write"]
    });
    std::fs::remove_dir_all(two.dir).unwrap();
}

/// The list beside the detail is dragged wider by its edge, keeps that width,
/// and takes its first one back with a double press (ahjo-e7re).
#[gpui::test]
fn the_list_is_dragged_wider_and_back(cx: &mut TestAppContext) {
    use gpui::{MouseButton, point};
    let running = start();
    let settings = fresh_dir("ahjo-harness-page-list-width");
    let cx = on_the_project(&running, &settings, cx);
    let grip = "column-grip-harness";
    until(cx, grip, |cx| cx.debug_bounds(grip).is_some());
    let first = cx.debug_bounds(grip).unwrap().center();
    let to = point(first.x + px(120.), first.y);
    cx.simulate_mouse_down(first, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let wide = cx.debug_bounds(grip).unwrap().center();
    assert_eq!(wide.x - first.x, px(120.));
    until(cx, "the width kept", |cx| {
        cx.executor().advance_clock(Duration::from_millis(300));
        std::fs::read_to_string(settings.join("app.json")).is_ok_and(|s| s.contains("columns"))
    });
    for count in [1, 2] {
        cx.simulate_event(gpui::MouseDownEvent {
            position: wide,
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: count,
            first_mouse: false,
        });
        cx.simulate_event(gpui::MouseUpEvent {
            position: wide,
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count: count,
        });
    }
    cx.run_until_parked();
    assert_eq!(cx.debug_bounds(grip).unwrap().center().x, first.x);
    std::fs::remove_dir_all(settings).unwrap();
}

/// Beside both lists a narrow window leaves the detail a small column: its
/// rows keep within it, and their words keep a line's width.
#[gpui::test]
fn a_narrow_window_keeps_every_row_whole(cx: &mut TestAppContext) {
    let running = start();
    let skill = running.home.join(".claude/skills/tidy");
    std::fs::create_dir_all(&skill).unwrap();
    let about = "Put a folder in order, with its files named for what they hold.";
    std::fs::write(
        skill.join("SKILL.md"),
        format!("---\nname: tidy\ndescription: {about}\n---\n"),
    )
    .unwrap();
    let hooks = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo stop"}]}]}}"#;
    std::fs::write(running.home.join(".claude/settings.json"), hooks).unwrap();
    let settings = fresh_dir("ahjo-harness-page-rows");
    let cx = on_the_project(&running, &settings, cx);
    until(cx, "the skill", |cx| {
        cx.debug_bounds("shape-skill-0").is_some()
    });
    // No list of sessions stands beside the page here: these last two leave
    // the column what 762 and 580, the app's least, do beside it.
    let narrowest = 400.;
    for width in [1600., 1280., 500., narrowest] {
        cx.simulate_resize(size(px(width), px(2400.)));
        cx.run_until_parked();
        for part in [
            "shape-instruction-0-name",
            "shape-instruction-1-name",
            "shape-skill-0-about",
            "shape-event-Stop",
            "shape-hook-~/.claude/settings.json-Stop-0-0",
            "shape-hook-~/.claude/settings.json-Stop-0-0-switch",
        ] {
            let at = cx.debug_bounds(part).expect(part);
            assert!(at.right() <= px(width), "{part} at {width}: {at:?}");
            // The switch alone is no words.
            assert!(
                part.ends_with("switch") || at.size.width >= px(90.),
                "{part} at {width}: {at:?}"
            );
        }
    }
    click(cx, "shape-hook-~/.claude/settings.json-Stop-0-0");
    // The form's title is whole, below what stands beside it if need be.
    for width in [500., 450., narrowest] {
        cx.simulate_resize(size(px(width), px(2400.)));
        cx.run_until_parked();
        let title = "pane-title-Hook";
        until(cx, title, |cx| cx.debug_bounds(title).is_some());
        let at = cx.debug_bounds(title).unwrap();
        assert!(
            at.right() <= px(width) && at.size.width >= px(30.),
            "{title} at {width}: {at:?}"
        );
    }
    for part in [
        "shape-back",
        "shape-hook-remove",
        "shape-hook-save",
        "shape-hook-field-Matching",
        "shape-hook-field-Timeout",
    ] {
        until(cx, part, |cx| cx.debug_bounds(part).is_some());
        let at = cx.debug_bounds(part).unwrap();
        assert!(at.right() <= px(narrowest), "{part}: {at:?}");
    }
    let field = cx.debug_bounds("shape-hook-field-Matching").unwrap();
    assert!(field.size.width >= px(90.), "{field:?}");
    click(cx, "shape-back");
    click(cx, "shape-hook-add");
    // The longest name it can go into is the project's own local file.
    for part in ["shape-into-0", "shape-into-1", "shape-into-2"] {
        until(cx, part, |cx| cx.debug_bounds(part).is_some());
        let at = cx.debug_bounds(part).unwrap();
        assert!(
            at.right() <= px(narrowest) && at.size.width >= px(90.),
            "{part}: {at:?}"
        );
    }
    let line = cx.debug_bounds("pane-title-New hook").unwrap().size.height;
    let at = cx.debug_bounds("shape-into-2").unwrap();
    assert!(at.size.height > line, "its words are on one line: {at:?}");
    click(cx, "shape-back");
    click(cx, "shape-instruction-0");
    let title = "pane-title-~/.claude/CLAUDE.md";
    until(cx, title, |cx| cx.debug_bounds(title).is_some());
    let at = cx.debug_bounds(title).unwrap();
    assert!(
        at.right() <= px(narrowest) && at.size.height > line,
        "{at:?}"
    );
    std::fs::remove_dir_all(settings).unwrap();
}

/// A laptop behind `door`, and a desk.
struct Two<'a> {
    nodes: [Served<Fixture>; 2],
    door: Door,
    /// Between the door and the laptop.
    late: Late,
    dir: PathBuf,
    shell: gpui::Entity<ahjo_app_shell::Shell>,
    cx: &'a mut VisualTestContext,
}

/// The page with the laptop chosen and read.
fn on_a_laptop_of_two(cx: &mut TestAppContext) -> Two<'_> {
    let nodes = [start(), start()];
    let late = Late::before(&nodes[0].url, "harness_read");
    let door = Door::to(&late.url);
    let dir = fresh_dir("ahjo-harness-page-offline");
    let mut saved = serde_json::json!({"node": door.url, "others": [nodes[1].url]});
    for (node, name) in nodes.iter().zip(["laptop", "desk"]) {
        saved["nodes"][&node.id] =
            serde_json::json!({"name": name, "device": name, "environment": "linux"});
    }
    let settings = dir.join("app.json");
    std::fs::write(&settings, saved.to_string()).unwrap();
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[ahjo_harness_app::build], None, Some(settings), window, cx)
    });
    app::click(cx, &format!("shape-node-{}", nodes[0].id));
    until(cx, "what it gives an agent", |cx| {
        bounds(cx, "shape-instruction-0").is_some()
    });
    Two {
        nodes,
        door,
        late,
        dir,
        shell,
        cx,
    }
}

fn cut_off(two: &mut Two) {
    two.door.set(Way::Shut);
    let shell = two.shell.clone();
    until(two.cx, "the laptop offline", |cx| {
        shell.read_with(cx, |s, cx| s.hub().read(cx).fleet.here().is_offline())
    });
}

fn bring_back(two: &mut Two) {
    two.door.set(Way::Open);
    two.shell
        .update(two.cx, |s, cx| s.hub().update(cx, |hub, cx| hub.redial(cx)));
}

fn says(two: &mut Two, words: &str) {
    let shell = two.shell.clone();
    until(two.cx, words, |cx| {
        let said = shell.read_with(cx, |s, cx| {
            let frame = s.hub().read(cx).frame.read(cx);
            frame.status_shown().map(|said| said.text.clone())
        });
        said.as_deref() == Some(words)
    });
}

/// The laptop does a change and goes before it can say so: the page says that
/// it may have been done. A file it was asked for says no such thing
/// (ahjo-y9tqk).
#[gpui::test]
fn a_change_without_an_answer_may_have_been_done(cx: &mut TestAppContext) {
    let mut two = on_a_laptop_of_two(cx);
    let file = two.nodes[0].home.join(".claude/settings.json");
    let hooks = r#"{"hooks":{"Stop":[{"hooks":[{"type":"command","command":"echo stop"}]}]}}"#;
    std::fs::write(&file, hooks).unwrap();
    click(two.cx, "shape-refresh");
    let hook = "shape-hook-~/.claude/settings.json-Stop-0-0";
    until(two.cx, "the hook", |cx| bounds(cx, hook).is_some());
    let may_be = "The hook may have been changed: look before you do it again.";
    let shell = two.shell.clone();
    let said = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, cx| {
            let frame = s.hub().read(cx).frame.read(cx);
            (frame.status_shown()).map_or_else(String::new, |said| said.text.to_string())
        })
    };

    two.late.hold.store(1, SeqCst);
    click(two.cx, "shape-instruction-0");
    until(two.cx, "the file's text held", |_| {
        two.late.held.load(SeqCst) == 1
    });
    cut_off(&mut two);
    until(two.cx, "the file not read", |cx| {
        said(cx).starts_with("Not read: laptop did not answer")
    });
    assert!(!said(two.cx).contains(may_be));
    bring_back(&mut two);
    until(two.cx, "the file, to edit", |cx| {
        bounds(cx, "shape-edit").is_some()
    });

    *two.late.asks.lock().unwrap() = "harness_switch_hook";
    two.late.hold.store(1, SeqCst);
    app::click(two.cx, &format!("{hook}-switch"));
    until(two.cx, "the switch's answer held", |_| {
        two.late.held.load(SeqCst) == 2
    });
    assert!(
        !std::fs::read_to_string(&file)
            .unwrap()
            .contains("echo stop")
    );
    cut_off(&mut two);
    until(two.cx, may_be, |cx| said(cx).ends_with(may_be));
    // The folder is read again, which fails: that is not said over it.
    for _ in 0..50 {
        two.cx.run_until_parked();
        assert!(said(two.cx).ends_with(may_be), "{}", said(two.cx));
        std::thread::sleep(Duration::from_millis(4));
    }
    // Back, it is there to look at.
    bring_back(&mut two);
    until(two.cx, "the hook shown as off", |cx| {
        bounds(cx, &format!("{hook}-off")).is_some()
    });
    assert!(said(two.cx).ends_with(may_be), "{}", said(two.cx));

    // The answer alone is lost: the folder is read again all the same.
    two.shell.update(two.cx, |s, cx| {
        let frame = s.hub().read(cx).frame.clone();
        frame.update(cx, |frame, _| frame.status = None)
    });
    two.late.cuts.store(true, SeqCst);
    two.late.hold.store(1, SeqCst);
    app::click(two.cx, &format!("{hook}-off-switch"));
    until(two.cx, may_be, |cx| said(cx).ends_with(may_be));
    until(two.cx, "the hook shown as on", |cx| {
        bounds(cx, hook).is_some()
    });
    std::fs::remove_dir_all(two.dir).unwrap();
}

/// A skill only Codex sees is open in Skills, with Claude Code the harness of
/// the Agent view: it stays open over a break in the link.
#[gpui::test]
fn an_open_skill_stays_when_its_device_is_back(cx: &mut TestAppContext) {
    let mut two = on_a_laptop_of_two(cx);
    let skill = two.nodes[0].home.join(".codex/skills/solo");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: solo\ndescription: Only for Codex\n---\n\n# Solo\n",
    )
    .unwrap();
    click(two.cx, "harness-sub-skills");
    let solo = format!("skill-{}", skill.join("SKILL.md").display());
    app::click(two.cx, &solo);
    // Its text is there once it can be edited.
    until(two.cx, "its text", |cx| {
        click(cx, "skill-edit");
        bounds(cx, "skill-save").is_some()
    });
    two.cx.simulate_keystrokes("escape");
    until(two.cx, "only read", |cx| bounds(cx, "skill-edit").is_some());
    cut_off(&mut two);
    click(two.cx, "agents-refresh");
    until(two.cx, "no list of it", |cx| bounds(cx, &solo).is_none());
    bring_back(&mut two);
    // Twice: the Agent view's own read, begun before these, is in by then.
    until(two.cx, "the list", |cx| bounds(cx, &solo).is_some());
    click(two.cx, "agents-refresh");
    until(two.cx, "the list again", |cx| bounds(cx, &solo).is_some());
    click(two.cx, "skill-edit");
    until(two.cx, "its editor", |cx| {
        bounds(cx, "skill-save").is_some()
    });
    two.cx.simulate_keystrokes("ctrl-end");
    two.cx.simulate_input("Typed");
    click(two.cx, "skill-save");
    until(two.cx, "what was typed, in the skill", |_| {
        std::fs::read_to_string(skill.join("SKILL.md")).is_ok_and(|t| t.ends_with("Typed"))
    });
    std::fs::remove_dir_all(two.dir).unwrap();
}

/// The laptop's Skills are asked for and the desk chosen before it answers:
/// that it never did is not said on the desk's list (ahjo-s3kcz).
#[gpui::test]
fn one_devices_late_failure_is_not_said_on_anothers_skills(cx: &mut TestAppContext) {
    let mut two = on_a_laptop_of_two(cx);
    // A folder both have, as the same path.
    let shared = two.dir.join("both");
    let skill = shared.join(".claude/skills/tidy/SKILL.md");
    std::fs::create_dir_all(skill.parent().unwrap()).unwrap();
    std::fs::write(&skill, "---\nname: tidy\ndescription: Tidies\n---\n").unwrap();
    click(two.cx, "shape-folder");
    two.cx.simulate_input(&shared.to_string_lossy());
    two.cx.simulate_keystrokes("enter");
    let chosen = format!("shape-dir-{}", shared.display());
    until(two.cx, "the folder both have", |cx| {
        bounds(cx, &chosen).is_some()
    });
    two.door.set(Way::Hung);
    click(two.cx, "harness-sub-skills");
    two.cx.run_until_parked();
    click(two.cx, "harness-sub-agent");
    app::click(two.cx, &format!("shape-node-{}", two.nodes[1].id));
    click(two.cx, "harness-sub-skills");
    let tidy = format!("skill-{}", skill.display());
    until(two.cx, "the desk's skills", |cx| {
        bounds(cx, &tidy).is_some()
    });
    // What the laptop was asked fails now.
    cut_off(&mut two);
    for _ in 0..50 {
        two.cx.run_until_parked();
        assert!(bounds(two.cx, "skills-error").is_none());
        std::thread::sleep(Duration::from_millis(4));
    }
    assert!(bounds(two.cx, &tidy).is_some());
    std::fs::remove_dir_all(two.dir).unwrap();
}

/// The user's skill and the project's may have one name: each row opens its
/// own (ahjo-s3kcz).
#[gpui::test]
fn two_skills_of_one_name_each_open_their_own(cx: &mut TestAppContext) {
    let running = start();
    let settings = fresh_dir("ahjo-harness-page-one-name");
    let skills = ["", "proj/"].map(|at| {
        let skill = running.home.join(format!("{at}.claude/skills/tidy"));
        std::fs::create_dir_all(&skill).unwrap();
        let text = "---\nname: tidy\ndescription: Tidies\n---\n";
        std::fs::write(skill.join("SKILL.md"), text).unwrap();
        skill.join("SKILL.md")
    });
    let cx = on_the_project(&running, &settings, cx);
    let chosen = format!("shape-dir-{}", running.home.join("proj").display());
    until(cx, "the project", |cx| bounds(cx, &chosen).is_some());
    click(cx, "harness-sub-skills");
    for skill in &skills {
        app::click(cx, &format!("skill-{}", skill.display()));
        until(cx, "its text to edit", |cx| {
            click(cx, "skill-edit");
            bounds(cx, "skill-save").is_some()
        });
        cx.simulate_keystrokes("ctrl-end");
        cx.simulate_input("Mine");
        click(cx, "skill-save");
        until(cx, "what was typed, in this one", |_| {
            std::fs::read_to_string(skill).unwrap().ends_with("Mine")
        });
        until(cx, "the editor closed", |cx| {
            bounds(cx, "skill-edit").is_some()
        });
    }
    std::fs::remove_dir_all(settings).unwrap();
}

/// A file picked while its device is away is read once it is back.
#[gpui::test]
fn a_file_picked_while_its_device_is_away_is_read_once_it_is_back(cx: &mut TestAppContext) {
    let mut two = on_a_laptop_of_two(cx);
    cut_off(&mut two);
    click(two.cx, "shape-instruction-0");
    says(&mut two, "Not read: laptop is offline");
    assert!(bounds(two.cx, "shape-edit").is_none());
    bring_back(&mut two);
    until(two.cx, "its text", |cx| bounds(cx, "shape-edit").is_some());
    std::fs::remove_dir_all(two.dir).unwrap();
}

/// The device shown goes offline: what was read of it stays, the other is a
/// click away, and one chosen while it was away is read once it is back.
#[gpui::test]
fn a_device_that_goes_offline_keeps_its_place_in_the_choice(cx: &mut TestAppContext) {
    let mut two = on_a_laptop_of_two(cx);
    let [laptop, desk] = [0, 1].map(|n| format!("shape-node-{}", two.nodes[n].id));
    let offline = format!("{laptop}-offline");
    let read = "shape-instruction-0";
    cut_off(&mut two);
    until(two.cx, "said to be offline", |cx| {
        bounds(cx, &offline).is_some()
    });
    app::click(two.cx, "shape-refresh");
    says(&mut two, "laptop is offline");
    let cx = &mut *two.cx;
    assert!(bounds(cx, read).is_some(), "as last read");
    app::click(cx, &desk);
    until(cx, "the other's", |cx| bounds(cx, read).is_some());

    app::click(cx, &laptop);
    // That read has failed, so what comes later is a new one.
    until(cx, "why nothing is read of it", |cx| {
        bounds(cx, "shape-error").is_some()
    });
    bring_back(&mut two);
    let cx = &mut *two.cx;
    until(cx, "read once it is back", |cx| bounds(cx, read).is_some());
    until(cx, "no longer said to be offline", |cx| {
        bounds(cx, &offline).is_none()
    });
    std::fs::remove_dir_all(two.dir).unwrap();
}
