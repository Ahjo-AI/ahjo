//! The user's `keys.toml`, beside `app.json`: it changes a group of
//! shortcuts or one of them, applies when it is edited, and never takes the
//! way back to the others. What it cannot do is said, and left as written.

use ahjo_app_kit::chords::Chord;
use ahjo_app_kit::keymap::{Combo, Mods, group::PANELS};
use ahjo_app_kit::{Host, Mounted, Page, keys_file, mount};
use ahjo_app_shell::Shell;
use ahjo_testkit::app::until;
use gpui::{App, Entity, FocusHandle, TestAppContext, VisualTestContext, Window, div, prelude::*};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

thread_local! {
    /// How often the page's two panels were toggled.
    static TOGGLED: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    /// The keys that reached what has the keyboard, as a terminal gets them.
    static TYPED: RefCell<Vec<String>> = const { RefCell::new(vec![]) };
}

/// A page with two panels on Ctrl+Shift+U and Ctrl+Shift+B, whose surface
/// takes every key it is left, as a terminal does.
struct Panels {
    focus: FocusHandle,
}

impl Page for Panels {
    const ID: &'static str = "panels";
    const TITLE: &'static str = "Panels";

    fn chords(&self, _: &App) -> Vec<Chord> {
        let add = |a: usize, b: usize| {
            move |_: &mut Window, _: &mut App| {
                let (x, y) = TOGGLED.get();
                TOGGLED.set((x + a, y + b));
            }
        };
        vec![
            Chord::new("Plugin panel", add(1, 0))
                .ctrl_shift("u")
                .id("plugins.panel")
                .group(PANELS)
                .everywhere(),
            Chord::new("Brain panel", add(0, 1))
                .ctrl_shift("b")
                .id("brain.panel")
                .group(PANELS)
                .everywhere(),
        ]
    }

    fn focus(&self, _: &App) -> Option<FocusHandle> {
        Some(self.focus.clone())
    }
}

impl Render for Panels {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(|e, _, cx| {
                TYPED.with(|t| t.borrow_mut().push(e.keystroke.key.clone()));
                // As a list's type-ahead does: a character is its own.
                if e.keystroke.key_char.is_some() {
                    cx.stop_propagation();
                }
            })
    }
}

fn panels(host: Host, window: &mut Window, cx: &mut App) -> Mounted {
    mount(host, window, cx, |_, _, cx| Panels {
        focus: cx.focus_handle(),
    })
}

/// No node answers there: the keys need none.
const NODE: &str = "http://127.0.0.1:9";

/// The app with this `keys.toml` (none for ""), and the file's path.
fn start<'a>(
    text: &str,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Shell>,
    PathBuf,
    tempfile::TempDir,
    &'a mut VisualTestContext,
) {
    TOGGLED.set((0, 0));
    TYPED.with(|t| t.borrow_mut().clear());
    let dir = tempfile::tempdir().expect("a scratch folder");
    let file = dir.path().join("keys.toml");
    if !text.is_empty() {
        std::fs::write(&file, text).unwrap();
    }
    let settings = dir.path().join("app.json");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(&[panels], Some(NODE.into()), Some(settings), window, cx)
    });
    cx.run_until_parked();
    (shell, file, dir, cx)
}

fn typed() -> Vec<String> {
    TYPED.with(|t| std::mem::take(&mut *t.borrow_mut()))
}

fn hint(id: &str, cx: &mut VisualTestContext) -> Option<String> {
    cx.update(|_, cx| keys_file::hint(id, cx))
}

/// Replaces the file as an editor does: whole, by a rename.
fn edit(file: &Path, text: &str) {
    let new = file.with_extension("new");
    std::fs::write(&new, text).unwrap();
    std::fs::rename(new, file).unwrap();
}

#[gpui::test]
fn a_group_and_one_action_have_the_keys_the_file_gives_them(cx: &mut TestAppContext) {
    let (_shell, _file, _dir, cx) = start(
        "[groups]\npanels = \"alt\"\n[actions]\n\"brain.panel\" = \"ctrl+shift+g\"\n",
        cx,
    );
    cx.simulate_keystrokes("alt-u alt-u ctrl-shift-g");
    assert_eq!(TOGGLED.get(), (2, 1), "each press toggles its panel");
    assert!(typed().is_empty(), "a chord's key is not typed too");
    // The keys they had are the terminal's.
    cx.simulate_keystrokes("ctrl-shift-u ctrl-shift-b alt-b");
    assert_eq!(TOGGLED.get(), (2, 1));
    assert_eq!(typed().len(), 3);
    assert_eq!(hint("plugins.panel", cx).as_deref(), Some("Alt+U"));
    assert_eq!(hint("brain.panel", cx).as_deref(), Some("Ctrl+Shift+G"));
}

#[gpui::test]
fn an_edit_applies_at_once_and_a_broken_or_missing_file_does_no_harm(cx: &mut TestAppContext) {
    let (shell, file, _dir, cx) = start("", cx);
    assert_eq!(hint("plugins.panel", cx).as_deref(), Some("Ctrl+Shift+U"));
    edit(&file, "[groups]\npanels = \"alt\"\n");
    until(cx, "the group on Alt", |cx| {
        hint("plugins.panel", cx).as_deref() == Some("Alt+U")
    });
    cx.simulate_keystrokes("alt-u");
    assert_eq!(TOGGLED.get(), (1, 0));

    // A slip while editing: the keys stay, it is said, and a change made
    // in the app does not write over what the user is writing.
    let slip = "[groups]\npanels = \"alt\n";
    edit(&file, slip);
    let said = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, cx| {
            let frame = s.hub().read(cx).frame.read(cx);
            (frame.status.as_ref().map(|s| s.text.clone())).unwrap_or_default()
        })
    };
    until(cx, "the slip said", |cx| said(cx).contains("does not read"));
    assert_eq!(hint("plugins.panel", cx).as_deref(), Some("Alt+U"));
    cx.update(|_, cx| {
        let keys = keys_file::keys(cx).unwrap();
        keys.update(cx, |k, cx| k.change(|f| f.set_group(PANELS, None), cx));
    });
    assert_eq!(std::fs::read_to_string(&file).unwrap(), slip);

    // Deleted, it is the defaults.
    std::fs::remove_file(&file).unwrap();
    until(cx, "the defaults", |cx| {
        hint("plugins.panel", cx).as_deref() == Some("Ctrl+Shift+U")
    });
}

#[gpui::test]
fn a_change_made_in_the_app_is_written_and_kept(cx: &mut TestAppContext) {
    let (_shell, file, _dir, cx) = start("# mine\n", cx);
    cx.update(|_, cx| {
        let keys = keys_file::keys(cx).unwrap();
        keys.update(cx, |k, cx| {
            let taken = Combo::parse("ctrl+shift+b").unwrap();
            let clash = k.preview(|f| f.set_action("plugins.panel", Some(Some(&taken))));
            assert_eq!(clash.len(), 1, "{clash:?}");
            assert_eq!(clash[0].name, "brain.panel");
            let free = Combo::parse("f8").unwrap();
            assert!(
                k.preview(|f| f.set_action("plugins.panel", Some(Some(&free))))
                    .is_empty()
            );
            k.set_action("plugins.panel", Some(Some(&free)), cx);
            k.set_action("brain.panel", Some(None), cx);
        });
    });
    cx.simulate_keystrokes("f8 ctrl-shift-b");
    assert_eq!(TOGGLED.get(), (1, 0));
    assert_eq!(hint("brain.panel", cx), None);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("# mine"), "{text}");
    assert!(text.contains("\"plugins.panel\" = \"f8\""), "{text}");
}

#[gpui::test]
fn every_shortcut_keeps_its_way_back(cx: &mut TestAppContext) {
    let (shell, _file, _dir, cx) = start("[actions]\n\"app.keys\" = \"\"\n", cx);
    assert_eq!(hint("app.keys", cx).as_deref(), Some("Ctrl+Shift+K"));
    cx.simulate_keystrokes("ctrl-shift-k");
    cx.run_until_parked();
    shell.read_with(cx, |s, cx| {
        assert!(s.hub().read(cx).frame.read(cx).stack.top().is_some())
    });
}

/// The report behind this (ahjo-fdjd): a note must name the key that works.
#[gpui::test]
fn the_zoom_has_the_keys_the_file_gives_it_and_its_note_names_them(cx: &mut TestAppContext) {
    let (shell, _file, _dir, cx) = start(
        "[actions]\n\"zoom.in\" = \"alt+plus\"\n\"zoom.reset\" = \"alt+0\"\n",
        cx,
    );
    let state = |cx: &mut VisualTestContext| {
        cx.run_until_parked();
        shell.read_with(cx, |s, cx| {
            let hub = s.hub().read(cx);
            let toast = hub.frame.read(cx).toast.as_ref().map(|t| t.text.clone());
            (hub.settings.size, toast.unwrap_or_default())
        })
    };
    cx.simulate_keystrokes("ctrl-=");
    assert_eq!(state(cx).0, 100, "its old key is the terminal's");
    cx.simulate_keystrokes("alt-=");
    assert_eq!(state(cx), (105, "App zoom 105% · Alt+0 resets".into()));
    cx.simulate_keystrokes("ctrl-0");
    assert_eq!(state(cx).0, 105);
    cx.simulate_keystrokes("alt-0");
    assert_eq!(state(cx).0, 100);
    // From the keys panel it zooms too, whatever its key.
    cx.update(|window, cx| ahjo_app_kit::zoom::ask(ahjo_app_kit::zoom::Zoom::In, window, cx));
    assert_eq!(state(cx).0, 105);
}

/// Opens Settings → Shortcuts and clicks what is called `name` there.
fn press(name: &'static str, cx: &mut VisualTestContext) {
    cx.run_until_parked();
    let at = cx.debug_bounds(name);
    let at = at.unwrap_or_else(|| panic!("{name} is not drawn"));
    cx.simulate_click(at.center(), gpui::Modifiers::default());
    cx.run_until_parked();
}

fn shortcuts(cx: &mut VisualTestContext) {
    cx.simulate_resize(gpui::size(gpui::px(1440.), gpui::px(1000.)));
    cx.simulate_keystrokes("ctrl-f9");
    press("settings-group-shortcuts", cx);
}

#[gpui::test]
fn a_shortcut_is_changed_by_pressing_its_new_keys(cx: &mut TestAppContext) {
    let (_shell, file, _dir, cx) = start("", cx);
    shortcuts(cx);
    press("shortcut-plugins.panel", cx);
    // Another action's key: said, not run, and not saved.
    cx.simulate_keystrokes("ctrl-shift-b");
    cx.run_until_parked();
    assert_eq!(TOGGLED.get(), (0, 0), "the popup takes the key");
    assert!(cx.debug_bounds("shortcut-save").is_none());
    cx.simulate_keystrokes("enter");
    assert!(!file.exists());
    cx.simulate_keystrokes("alt-g");
    press("shortcut-save", cx);
    assert_eq!(hint("plugins.panel", cx).as_deref(), Some("Alt+G"));
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(
        written.contains("\"plugins.panel\" = \"alt+g\""),
        "{written}"
    );
    cx.simulate_keystrokes("alt-g");
    assert_eq!(TOGGLED.get(), (1, 0), "it works at once");

    press("shortcut-plugins.panel-restore", cx);
    assert_eq!(hint("plugins.panel", cx).as_deref(), Some("Ctrl+Shift+U"));
}

#[gpui::test]
fn a_group_changes_only_once_its_preview_is_accepted(cx: &mut TestAppContext) {
    let (_shell, _file, _dir, cx) = start("[actions]\n\"brain.panel\" = \"ctrl+shift+g\"\n", cx);
    shortcuts(cx);
    press("shortcuts-panels-alt", cx);
    assert!(cx.debug_bounds("shortcut-change").is_some());
    assert_eq!(hint("plugins.panel", cx).as_deref(), Some("Ctrl+Shift+U"));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.debug_bounds("shortcut-change").is_none(), "Esc cancels");
    assert_eq!(hint("plugins.panel", cx).as_deref(), Some("Ctrl+Shift+U"));

    press("shortcuts-panels-alt", cx);
    press("shortcut-save", cx);
    assert_eq!(hint("plugins.panel", cx).as_deref(), Some("Alt+U"));
    // Its own key outlives the group's change.
    assert_eq!(hint("brain.panel", cx).as_deref(), Some("Ctrl+Shift+G"));

    press("shortcuts-restore", cx);
    assert_eq!(hint("plugins.panel", cx).as_deref(), Some("Ctrl+Shift+U"));
    assert_eq!(hint("brain.panel", cx).as_deref(), Some("Ctrl+Shift+B"));
}

#[gpui::test]
fn a_refused_key_names_what_has_it_and_a_group_leaves_who_cannot_follow(cx: &mut TestAppContext) {
    let (_shell, _file, _dir, cx) = start("[actions]\n\"plugins.panel\" = \"alt+b\"\n", cx);
    let keys = cx.update(|_, cx| keys_file::keys(cx).unwrap());
    keys.read_with(cx, |k, _| {
        let refused = |key: &str| k.refuses("plugins.panel", &Combo::parse(key).unwrap());
        assert_eq!(refused("ctrl+shift+b"), ["Ctrl+Shift+B is Brain panel"]);
        assert_eq!(refused("alt+f4"), ["Alt+F4 closes the window in Windows"]);
        assert!(refused("alt+g").is_empty());
    });
    // Alt+B is the plugin panel's own, so Brain keeps the key it has.
    keys.update(cx, |k, cx| {
        let entry = k.group_entry(PANELS, Mods::ALT);
        k.change(|f| f.set_group(PANELS, entry), cx);
        assert!(k.problems().is_empty());
        assert_eq!(k.stays("brain.panel"), Some("Alt+B is Plugin panel"));
        // It follows once the key is free; then its key is refused others.
        k.set_action("plugins.panel", None, cx);
        assert_eq!(k.of("brain.panel")[0].words(), "Alt+B");
        let taken = Combo::parse("alt+b").unwrap();
        assert_eq!(k.refuses("plugins.panel", &taken), ["Alt+B is Brain panel"]);
        k.set_action("plugins.panel", Some(Some(&taken)), cx);
    });
    assert_eq!(hint("brain.panel", cx).as_deref(), Some("Ctrl+Shift+B"));
    assert_eq!(hint("plugins.panel", cx).as_deref(), Some("Alt+B"));
}

/// A group's change writes its own entry alone: an edit the app has not
/// heard of and every action's own key are kept, there and back.
#[gpui::test]
fn a_groups_change_keeps_an_unheard_edit_and_every_own_key(cx: &mut TestAppContext) {
    let (_shell, file, _dir, cx) = start("", cx);
    shortcuts(cx);
    press("shortcuts-panels-alt", cx);
    let own = "[actions]\n\"brain.panel\" = \"ctrl+shift+b\" # mine\n";
    std::fs::write(&file, own).unwrap();
    press("shortcut-save", cx);
    assert_eq!(hint("plugins.panel", cx).as_deref(), Some("Alt+U"));
    assert_eq!(hint("brain.panel", cx).as_deref(), Some("Ctrl+Shift+B"));
    press("shortcuts-panels-ctrl-shift", cx);
    press("shortcut-save", cx);
    let left = std::fs::read_to_string(&file).unwrap();
    assert!(left.contains(own), "{left}");
    press("shortcuts-panels-alt", cx);
    press("shortcut-save", cx);
    assert_eq!(hint("brain.panel", cx).as_deref(), Some("Ctrl+Shift+B"));
}

/// A group on modifiers none of its actions can follow is said to change
/// nothing, and can be put back where the file has it so.
#[gpui::test]
fn a_group_nobody_can_follow_is_refused_and_can_be_put_back(cx: &mut TestAppContext) {
    let own = "[actions]\n\"plugins.panel\" = \"alt+b\"\n";
    let (_shell, file, _dir, cx) = start(own, cx);
    shortcuts(cx);
    press("shortcuts-panels-alt", cx);
    assert!(cx.debug_bounds("shortcut-save").is_none());
    cx.simulate_keystrokes("escape");
    edit(&file, &format!("{own}[groups]\npanels = \"alt\"\n"));
    until(cx, "the edit read", |cx| {
        cx.update(|_, cx| {
            let keys = keys_file::keys(cx).unwrap();
            keys.read(cx).stays("brain.panel").is_some()
        })
    });
    press("shortcuts-panels-ctrl-shift", cx);
    press("shortcut-save", cx);
    let left = std::fs::read_to_string(&file).unwrap();
    assert!(left.contains(own) && !left.contains("panels ="), "{left}");
}

#[gpui::test]
fn a_change_in_settings_keeps_what_was_just_written_and_what_it_does_not_know(
    cx: &mut TestAppContext,
) {
    let (_shell, file, _dir, cx) = start("", cx);
    let keys = cx.update(|_, cx| keys_file::keys(cx).unwrap());
    // Before the app has heard of the edit.
    let text = "# mine\n[actions]\n\"brain.panel\" = \"alt+g\"\n\"later.action\" = \"alt+l\"\n";
    std::fs::write(&file, text).unwrap();
    let key = Combo::parse("alt+p").unwrap();
    keys.update(cx, |k, cx| {
        k.set_action("plugins.panel", Some(Some(&key)), cx)
    });
    assert_eq!(hint("brain.panel", cx).as_deref(), Some("Alt+G"));
    assert_eq!(hint("plugins.panel", cx).as_deref(), Some("Alt+P"));
    keys.update(cx, |k, cx| k.restore_all(cx));
    let left = std::fs::read_to_string(&file).unwrap();
    assert!(
        left.contains("# mine") && left.contains("later.action"),
        "{left}"
    );
    assert!(!left.contains(".panel"), "{left}");
}

/// The platforms report Alt+Shift+2 as Alt and the character on it.
#[gpui::test]
fn a_zoom_key_with_shift_works_as_the_platforms_report_it(cx: &mut TestAppContext) {
    let (shell, _file, _dir, cx) = start("[actions]\n\"zoom.in\" = \"alt+shift+2\"\n", cx);
    cx.simulate_modifiers_change(gpui::Modifiers {
        alt: true,
        shift: true,
        ..Default::default()
    });
    cx.simulate_keystrokes("alt-@");
    cx.run_until_parked();
    let size = shell.read_with(cx, |s, cx| s.hub().read(cx).settings.size);
    assert_eq!(size, 105);
}
