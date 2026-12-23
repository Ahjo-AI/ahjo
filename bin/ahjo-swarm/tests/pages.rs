//! The app's real list of pages mounts together: no two share an id, a
//! frame kind, an `everywhere` chord or a setting key, and none takes a kind
//! the link or the shell owns; its chords keep the key map. The hub never
//! dials a node.

use ahjo_app_kit::Hub;
use ahjo_app_kit::keymap::{Combo, Mods};
use ahjo_app_kit::link::socket::Net;
use ahjo_app_shell::shell::mount;
use gpui::{AppContext, TestAppContext};

#[gpui::test]
fn the_listed_pages_mount_together(cx: &mut TestAppContext) {
    cx.update(ahjo_app_shell::prepare);
    let cx = cx.add_empty_window();
    let (tx, _rx) = async_channel::unbounded();
    let mounted = cx.update(|window, cx| {
        let hub = cx.new(|cx| Hub::new(Net::start(), tx, None, cx));
        mount(ahjo_app_swarm::PAGES, &hub, window, cx).map(|pages| (pages.len(), pages[0].meta.id))
    });
    // Each listed page, and the shell's Settings page.
    assert_eq!(
        mounted.unwrap(),
        (ahjo_app_swarm::PAGES.len() + 1, "sessions")
    );
}

/// Swarm had a Brain tab; Ahjo Brain is its own app now, and Swarm keeps
/// only the Brain panel (Ctrl+Shift+B). A settings file the tab wrote to still
/// opens, keeps what it holds, and shows no Brain tab.
#[gpui::test]
fn a_settings_file_from_the_brain_tab_still_opens(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("ahjo-swarm-brain-tab-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("app.json");
    std::fs::write(&path, r#"{"theme": "nord", "brain": {"read": 18}}"#).unwrap();
    cx.update(ahjo_app_shell::prepare);
    let cx = cx.add_empty_window();
    let (tx, _rx) = async_channel::unbounded();
    let settings = path.clone();
    let (tabs, theme, brain) = cx.update(|window, cx| {
        let hub = cx.new(|cx| Hub::new(Net::start(), tx, Some(settings), cx));
        let pages = mount(ahjo_app_swarm::PAGES, &hub, window, cx).unwrap();
        let settings = &hub.read(cx).settings;
        (
            pages
                .iter()
                .filter(|p| p.meta.tab)
                .map(|p| p.meta.id)
                .collect::<Vec<_>>(),
            settings.theme.clone(),
            settings.sections.get("brain").cloned(),
        )
    });
    assert_eq!(theme, "nord", "the file was read");
    assert_eq!(brain, Some(serde_json::json!({"read": 18})), "and kept");
    assert!(!path.with_extension("json.broken").exists());
    assert!(!tabs.contains(&"brain"), "there is no Brain tab: {tabs:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The key map chosen on the desk (AH63), held on the real pages: every
/// chord is Ctrl+Shift and a letter or Ctrl with a digit, Tab, a function
/// key or `,`; every Alt key and every plain Ctrl letter is the program's,
/// on every page.
#[gpui::test]
fn every_alt_key_and_plain_ctrl_letter_is_the_programs(cx: &mut TestAppContext) {
    use ahjo_app_kit::chords::{KeyLike, Keyboard, Verdict, route};
    // The shell's pages ask the hub, whose link runs on its own thread.
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (tx, _rx) = async_channel::unbounded();
    let (shell, cx) = cx.add_window_view(|window, cx| {
        let hub = cx.new(|cx| Hub::new(Net::start(), tx, None, cx));
        let pages = mount(ahjo_app_swarm::PAGES, &hub, window, cx).unwrap();
        ahjo_app_shell::Shell::new(hub, pages, window, cx)
    });
    cx.run_until_parked();
    let on = Keyboard {
        on: true,
        surfaces: false,
        kept: false,
    };
    let key = |key: &str, ctrl, alt, shift| KeyLike {
        key: key.into(),
        ch: Some(key.into()),
        ctrl,
        alt,
        shift,
        ..Default::default()
    };
    let label = |all: &[ahjo_app_kit::chords::Chord], k: KeyLike| match route(&k, &on, all) {
        Verdict::Direct(row) => Some(row.label),
        _ => None,
    };
    // Each listed page, and the shell's Settings page.
    let pages = ahjo_app_swarm::PAGES.len() + 1;
    let letters: Vec<String> = ('a'..='z').map(String::from).collect();
    let others = [
        "1", "2", "9", "+", "-", "tab", "enter", "space", "left", "f1",
    ];
    for i in 0..pages {
        let all = shell.update_in(cx, |s, window, cx| {
            s.show(i, window, cx);
            s.chords(cx)
        });
        let page = shell.read_with(cx, |s, _| s.shown_page());
        for k in letters.iter().map(String::as_str).chain(others) {
            for shift in [false, true] {
                assert_eq!(
                    label(&all, key(k, false, true, shift)),
                    None,
                    "{page:?}: Alt+{k}"
                );
                // AltGr: Ctrl+Alt on Windows.
                assert_eq!(
                    label(&all, key(k, true, true, shift)),
                    None,
                    "{page:?}: AltGr+{k}"
                );
            }
        }
        for k in &letters {
            assert_eq!(
                label(&all, key(k, true, false, false)),
                None,
                "{page:?}: Ctrl+{k}"
            );
        }
    }
    // The map, from the Sessions page.
    let all = shell.update_in(cx, |s, window, cx| {
        s.show(0, window, cx);
        s.chords(cx)
    });
    for (k, shift, want) in [
        ("m", true, "Overview of every session"),
        ("j", true, "Issues beside, or put the item beside away"),
        ("i", true, "Files panel"),
        ("b", true, "Brain panel"),
        ("enter", true, "Send from the focused session"),
        ("space", true, "Go to the session that asks or reported"),
        (
            "n",
            true,
            "Launcher in the focused window, or over another page",
        ),
        (
            "t",
            true,
            "Quick shell (terminal) beside this window, or in Peek",
        ),
        ("s", true, "Sessions panel"),
        ("e", true, "Menu of the focused window"),
        ("p", true, "Find a session by name; Enter peeks the match"),
        ("f", true, "Find text in every session's output"),
        ("o", true, "Find a file and open it"),
        ("f12", true, "Report an issue"),
        ("u", true, "Plugin panel"),
        ("k", true, "Every shortcut"),
        ("+", true, "Add a window"),
        ("-", true, "Remove the last empty window"),
        ("1", false, "Sessions tab 1"),
        ("tab", false, "Next window"),
        ("tab", true, "Previous window"),
        ("f1", false, "Show Sessions"),
        ("f2", false, "Show Files"),
        ("f3", false, "Show Harness"),
        ("f4", false, "Show Issues"),
        ("f5", false, "Show Relays"),
        ("f6", false, "Show Operations"),
        ("f7", false, "Show Processes"),
        ("f8", false, "Show Machine"),
        ("f9", false, "Show Settings"),
        (",", false, "Show Settings"),
    ] {
        assert_eq!(
            label(&all, key(k, true, false, shift)).as_deref(),
            Some(want),
            "Ctrl{}+{k}",
            if shift { "+Shift" } else { "" }
        );
    }
    // The Keys panel finds the quick shell by either word.
    let rows = ahjo_app_kit::chords::rows(&all);
    for word in ["terminal", "shell"] {
        assert!(
            ahjo_app_kit::chords::filter(&rows, word)
                .iter()
                .any(|r| r.label.starts_with("Quick shell")),
            "{word}"
        );
    }
    // While Files shows, Ctrl+Shift+T reopens its closed tab: the key is
    // the page's, not the quick shell's (ahjo-idfw).
    let all = shell.update_in(cx, |s, window, cx| {
        assert!(s.show_id("files", window, cx));
        s.chords(cx)
    });
    assert_eq!(label(&all, key("t", true, false, true)), None);
}

/// A key a page takes in its own key handler, without declaring it, is
/// out of sight of the shell: another page's chord that works everywhere
/// can take the same key and win it while this page shows, and the Keys
/// panel does not list it (ahjo-idfw: Files' Ctrl+Shift+T, reopen the
/// closed tab, under the quick shell). So every page, shown as Swarm
/// shows it with shortcuts off, takes no chord-shaped key it has not
/// declared among its own chords.
#[gpui::test]
fn every_key_a_page_takes_is_one_it_declares(cx: &mut TestAppContext) {
    use ahjo_app_kit::chords::{Chord, KeyLike, direct};
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (tx, _rx) = async_channel::unbounded();
    let mut declared: Vec<(ahjo_app_kit::page::Meta, bool, Vec<Chord>)> = vec![];
    let (shell, cx) = cx.add_window_view(|window, cx| {
        let hub = cx.new(|cx| Hub::new(Net::start(), tx, None, cx));
        let pages = mount(ahjo_app_swarm::PAGES, &hub, window, cx).unwrap();
        declared = (pages.iter())
            .map(|p| (p.meta, p.meta.tab, p.chords(cx)))
            .collect();
        // Shortcuts off: every key but the Keys panel's own reaches the page.
        hub.update(cx, |h, _| h.settings.keys = false);
        ahjo_app_shell::Shell::new(hub, pages, window, cx)
    });
    cx.run_until_parked();
    // The keys the user may give a shortcut: with Ctrl+Shift, Ctrl or Alt.
    // What a page takes itself it declares, as a chord or a fixed key, or
    // Settings would let a shortcut take it.
    let mut keys: Vec<(String, bool)> = ('a'..='z')
        .filter(|c| *c != 'k')
        .map(|c| (c.to_string(), true))
        .collect();
    for k in [
        "1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "tab", "enter", "space", "=", "-",
    ] {
        keys.push((k.into(), true));
    }
    for k in ["1", "2", "3", "4", "5", "6", "7", "8", "9", "0", "tab", ","] {
        keys.push((k.into(), false));
    }
    for n in 1..=12 {
        keys.push((format!("f{n}"), false));
        keys.push((format!("f{n}"), true));
    }
    let mut strokes: Vec<(String, Mods, String)> = (keys.into_iter())
        .map(|(key, shift)| match shift {
            true => (format!("ctrl-shift-{key}"), Mods::CTRL_SHIFT, key),
            false => (format!("ctrl-{key}"), Mods::CTRL, key),
        })
        .collect();
    let letters = ('a'..='z').map(String::from);
    let moves = ["left", "right", "up", "down", "enter", "pageup", "pagedown"].map(String::from);
    for key in letters.chain(moves) {
        strokes.push((format!("ctrl-{key}"), Mods::CTRL, key.clone()));
        strokes.push((format!("alt-{key}"), Mods::ALT, key));
    }
    for n in 1..=12 {
        strokes.push((format!("f{n}"), Mods::default(), format!("f{n}")));
    }
    // Redo, Ctrl+Shift+Z (or Y), is every editable surface's: the kit's
    // fields and code, the Relays canvas. So no chord may take it.
    let redo = |key: &str, shift: bool| shift && (key == "z" || key == "y");
    for (page, _, own) in &declared {
        for c in own {
            assert!(
                !c.keys.iter().any(|k| redo(&k.key, k.mods.shift)),
                "{}'s {} takes Redo",
                page.id,
                c.label
            );
        }
    }
    let tabs: Vec<usize> = (0..declared.len()).filter(|&i| declared[i].1).collect();
    let mut undeclared = vec![];
    for &i in &tabs {
        let (page, _, own) = &declared[i];
        let away = *tabs.iter().find(|&&t| t != i).unwrap();
        for (stroke, mods, key) in &strokes {
            // No shortcut can have it at all.
            if Combo::new(*mods, key).reserved().is_some() {
                continue;
            }
            // Shown afresh for each key, as the user comes to it: what an
            // earlier key opened is put away and the page has the keyboard.
            shell.update_in(cx, |s, window, cx| {
                s.show(away, window, cx);
                s.show(i, window, cx);
            });
            cx.run_until_parked();
            let keystroke = gpui::Keystroke::parse(stroke.clone().leak()).expect("a keystroke");
            // The app's zoom, and a focused field's own keys (its keymap:
            // Redo on Ctrl+Shift+Z), are the kit's on every page, not this
            // page's.
            let kits = cx
                .update(|window, cx| ahjo_app_kit::zoom::from_key(&keystroke, window, cx))
                .is_some()
                || cx.update(|window, _| {
                    !(window.possible_bindings_for_input(std::slice::from_ref(&keystroke)))
                        .is_empty()
                });
            if kits || redo(key, mods.shift) {
                continue;
            }
            let taken = cx.update(|window, cx| window.dispatch_keystroke(keystroke, cx));
            cx.run_until_parked();
            let like = KeyLike {
                key: key.clone(),
                ctrl: mods.ctrl,
                shift: mods.shift,
                alt: mods.alt,
                ..Default::default()
            };
            let fixed = (page.fixed_keys.iter())
                .any(|(fixed, _)| Combo::parse(fixed).is_ok_and(|k| k.matches(&like)));
            if taken && !fixed && direct(&like, own).is_none() {
                undeclared.push(format!("{}: {stroke}", page.id));
            }
        }
    }
    assert!(
        undeclared.is_empty(),
        "keys a page takes without declaring them: {undeclared:?}"
    );
}

/// The keys panel lists the shortcuts by where they work: the page in view
/// first under its name, then Ahjo Swarm's own, then each other page's
/// that work everywhere. A search keeps the groups of the rows it finds
/// (ahjo-zv5h).
#[gpui::test]
fn the_keys_panel_lists_the_page_in_view_first_and_groups_the_rest(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (tx, _rx) = async_channel::unbounded();
    let (shell, cx) = cx.add_window_view(|window, cx| {
        let hub = cx.new(|cx| Hub::new(Net::start(), tx, None, cx));
        let pages = mount(ahjo_app_swarm::PAGES, &hub, window, cx).unwrap();
        ahjo_app_shell::Shell::new(hub, pages, window, cx)
    });
    cx.simulate_resize(gpui::size(gpui::px(1400.), gpui::px(4000.)));
    cx.run_until_parked();
    // The panel's own chord, as Ctrl+Shift+K runs it.
    let keys = |cx: &mut gpui::VisualTestContext| {
        shell.update_in(cx, |s, window, cx| {
            assert!(s.run_chord("Every shortcut", window, cx))
        });
        cx.run_until_parked();
    };
    let top = |cx: &mut gpui::VisualTestContext, what: &str| {
        cx.debug_bounds(what.to_string().leak()).map(|b| b.top())
    };
    for (id, title, own) in [
        (
            "sessions",
            "Sessions",
            "Quick shell (terminal) beside this window, or in Peek",
        ),
        ("files", "Files", "Reopen the closed file tab"),
        ("scheduled", "Operations", "New scheduled prompt"),
    ] {
        shell.update_in(cx, |s, window, cx| {
            assert!(s.show_id(id, window, cx), "{id}")
        });
        keys(cx);
        let page = top(cx, &format!("keys-group-{title}")).expect(title);
        let app = top(cx, "keys-group-Ahjo Swarm").expect("the app's own");
        let row = top(cx, &format!("keys-row-{own}")).expect(own);
        assert!(page < row && row < app, "{title}: its keys come first");
        assert!(
            top(cx, "keys-row-Every shortcut").is_some_and(|r| r > app),
            "{title}: the app's own under its name"
        );
        let others = ["Sessions", "Files"].into_iter().filter(|o| *o != title);
        for other in others {
            assert!(
                top(cx, &format!("keys-group-{other}")).is_some_and(|o| o > app),
                "{title}: {other}'s everywhere keys after the app's"
            );
        }
        if id == "files" {
            // One meaning per key: on Files Ctrl+Shift+O goes to a symbol,
            // so Find a file is listed without it.
            assert!(top(cx, "keys-of-Go to a symbol in the file-Ctrl+Shift+O").is_some());
            assert!(top(cx, "keys-of-Find a file and open it-").is_some());
            assert!(top(cx, "keys-of-Find a file and open it-Ctrl+Shift+O").is_none());
        }
        keys(cx);
    }
    // With a search, the group of the best match comes first, and its
    // row is the one Enter runs: on Files, 'close' finds Sessions' Close
    // Peek before Files' Reopen the closed file tab.
    shell.update_in(cx, |s, window, cx| assert!(s.show_id("files", window, cx)));
    keys(cx);
    cx.simulate_input("close");
    cx.run_until_parked();
    let sessions = top(cx, "keys-group-Sessions").expect("Sessions");
    let best = top(cx, "keys-row-Close Peek").expect("Close Peek");
    assert!(sessions < best);
    assert!(top(cx, "keys-group-Files").is_some_and(|f| f > best));
    keys(cx);
    // A search keeps the groups of what it finds, and only those.
    keys(cx);
    cx.simulate_input("terminal");
    cx.run_until_parked();
    assert!(top(cx, "keys-group-Sessions").is_some());
    assert!(
        top(
            cx,
            "keys-row-Quick shell (terminal) beside this window, or in Peek"
        )
        .is_some()
    );
    for gone in ["Operations", "Files", "Ahjo Swarm"] {
        assert!(top(cx, &format!("keys-group-{gone}")).is_none(), "{gone}");
    }
}
