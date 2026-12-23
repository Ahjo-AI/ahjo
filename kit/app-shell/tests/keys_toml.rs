//! The user's `keys.toml`, beside `app.json`: it changes a group of
//! shortcuts or one of them, applies when it is edited, and never takes the
//! way back to the others. What it cannot do is said, and left as written.

use ahjo_app_kit::chords::Chord;
use ahjo_app_kit::global_key::State;
use ahjo_app_kit::keymap::{Combo, Mods, group::PANELS};
use ahjo_app_kit::{Host, Mounted, Page, keys_file, mount};
use ahjo_app_shell::Shell;
use ahjo_app_shell::global_key::{Holder, Said};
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
    let own = "[actions]\n\"app.panel\" = \"alt+h\"\n\"plugins.panel\" = \"alt+b\"\n";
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

/// The report key's chord, on a page as the Issues page has it, and what a
/// fake system is asked for and answers.
struct Reports;

impl Page for Reports {
    const ID: &'static str = "reports";
    const TITLE: &'static str = "Reports";

    fn chords(&self, _: &App) -> Vec<Chord> {
        vec![
            Chord::new("Report", |_, _| {
                let (x, y) = TOGGLED.get();
                TOGGLED.set((x + 1, y));
            })
            .ctrl_shift("f12")
            .id("app.report")
            .global()
            .everywhere(),
        ]
    }
}

impl Render for Reports {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

fn reports(host: Host, window: &mut Window, cx: &mut App) -> Mounted {
    mount(host, window, cx, |_, _, _| Reports)
}

type Asked = std::rc::Rc<RefCell<Vec<Option<String>>>>;

fn followed<'a>(
    text: &str,
    hands_none_over: Option<&'static str>,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Shell>,
    PathBuf,
    tempfile::TempDir,
    Asked,
    async_channel::Sender<Said>,
    &'a mut VisualTestContext,
) {
    TOGGLED.set((0, 0));
    let dir = tempfile::tempdir().expect("a scratch folder");
    let file = dir.path().join("keys.toml");
    std::fs::write(&file, text).unwrap();
    let settings = dir.path().join("app.json");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (say, said) = async_channel::unbounded();
    let asked = Asked::default();
    let heard = asked.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        let mut shell =
            ahjo_app_shell::start(&[reports], Some(NODE.into()), Some(settings), window, cx);
        let hold = move |key: Option<Combo>| {
            heard.borrow_mut().push(key.map(|k| k.to_string()));
        };
        let holder = Holder {
            hold: Box::new(hold),
            said,
        };
        shell.follow_global_key(
            "app.report",
            "Report",
            hands_none_over.map_or(Ok(holder), Err),
            window,
            cx,
        );
        shell
    });
    cx.run_until_parked();
    (shell, file, dir, asked, say, cx)
}

fn key(text: &str) -> Combo {
    Combo::parse(text).unwrap()
}

fn stands(cx: &mut VisualTestContext) -> State {
    cx.run_until_parked();
    cx.update(|_, cx| ahjo_app_kit::global_key::state(cx))
}

/// ahjo-59sb.10: the system is asked for the key the user chose, gives it
/// back when it changes or shortcuts are off, and a key another program has
/// is said once and asked for again when the user comes back to the window.
#[gpui::test]
fn the_global_key_is_the_one_the_user_chose(cx: &mut TestAppContext) {
    let (shell, _file, _dir, asked, say, cx) = followed("", None, cx);
    let took = |asked: &Asked| std::mem::take(&mut *asked.borrow_mut());
    let words = |text: &str| Some(text.to_string());
    assert_eq!(took(&asked), [words("ctrl+shift+f12")]);
    say.try_send(Said::Held(key("ctrl+shift+f12"))).unwrap();
    assert_eq!(stands(cx), State::Held(key("ctrl+shift+f12")));
    say.try_send(Said::Pressed(key("ctrl+shift+f12"))).unwrap();
    cx.run_until_parked();
    assert_eq!(TOGGLED.get().0, 1, "a press runs the action");

    let set = |to: &str, cx: &mut VisualTestContext| {
        cx.update(|_, cx| {
            let keys = keys_file::keys(cx).unwrap();
            keys.update(cx, |k, cx| {
                k.set_action("app.report", Some(Some(&key(to))), cx)
            });
        });
        cx.run_until_parked();
    };
    set("alt+shift+r", cx);
    assert_eq!(took(&asked), [words("alt+shift+r")]);
    // What the system still says of the old key counts for nothing.
    say.try_send(Said::Pressed(key("ctrl+shift+f12"))).unwrap();
    say.try_send(Said::Taken(key("alt+shift+r"))).unwrap();
    assert_eq!(stands(cx), State::Taken(key("alt+shift+r")));
    assert_eq!(TOGGLED.get().0, 1);
    let line = |cx: &mut VisualTestContext| {
        shell.read_with(cx, |s, cx| {
            let frame = s.hub().read(cx).frame.read(cx);
            (frame.status.as_ref().map(|s| s.text.clone())).unwrap_or_default()
        })
    };
    let said = line(cx);
    assert!(said.starts_with("Alt+Shift+R is held by another"), "{said}");
    // It still works inside the window, and is asked for on the way back.
    cx.simulate_keystrokes("alt-shift-r");
    cx.run_until_parked();
    assert_eq!(TOGGLED.get().0, 2);
    cx.deactivate_window();
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    assert_eq!(took(&asked).last(), Some(&words("alt+shift+r")));
    // Said once: the user closed the line, and it is still so.
    shell.update(cx, |s, cx| {
        let frame = s.hub().read(cx).frame.clone();
        frame.update(cx, |f, _| f.status = None);
    });
    say.try_send(Said::Taken(key("alt+shift+r"))).unwrap();
    cx.run_until_parked();
    assert_eq!(line(cx), "");
    // Another key is another matter; Settings asks for it again too, and
    // what the line said goes once the key is held.
    set("alt+shift+t", cx);
    say.try_send(Said::Taken(key("alt+shift+t"))).unwrap();
    cx.run_until_parked();
    assert!(line(cx).starts_with("Alt+Shift+T is held"), "{}", line(cx));
    took(&asked);
    shortcuts(cx);
    assert_eq!(took(&asked), [words("alt+shift+t")]);
    say.try_send(Said::Held(key("alt+shift+t"))).unwrap();
    assert_eq!(stands(cx), State::Held(key("alt+shift+t")));
    assert_eq!(line(cx), "");

    let hub = shell.read_with(cx, |s, _| s.hub().clone());
    hub.update(cx, |h, cx| {
        h.settings.keys = false;
        cx.notify();
    });
    assert_eq!(stands(cx), State::ShortcutsOff);
    assert_eq!(took(&asked), [None], "off, it is given back");
}

/// The system takes the key before the popup could hear it.
#[gpui::test]
fn the_held_key_pressed_in_settings_is_recorded_not_run(cx: &mut TestAppContext) {
    let (_shell, file, _dir, _asked, say, cx) =
        followed("[actions]\n\"app.report\" = \"alt+shift+r\"\n", None, cx);
    say.try_send(Said::Held(key("alt+shift+r"))).unwrap();
    shortcuts(cx);
    cx.update(|window, _| window.activate_window());
    press("shortcut-app.report", cx);
    say.try_send(Said::Pressed(key("alt+shift+r"))).unwrap();
    cx.run_until_parked();
    assert_eq!(TOGGLED.get().0, 0);
    assert!(cx.debug_bounds("shortcut-save").is_some());
    // One every program uses is refused.
    cx.simulate_keystrokes("ctrl-s");
    cx.run_until_parked();
    assert!(cx.debug_bounds("shortcut-save").is_none());
    cx.simulate_keystrokes("ctrl-shift-r");
    press("shortcut-save", cx);
    let written = std::fs::read_to_string(&file).unwrap();
    assert!(written.contains("ctrl+shift+r"), "{written}");
}

/// ahjo-59sb.11: a system that hands no key over leaves the key to Swarm's
/// window, and Settings says so.
#[gpui::test]
fn where_no_key_is_handed_over_it_works_inside_the_window(cx: &mut TestAppContext) {
    let (shell, _file, _dir, asked, _say, cx) = followed("", Some("Wayland"), cx);
    assert_eq!(stands(cx), State::Unavailable("Wayland"));
    cx.simulate_keystrokes("ctrl-shift-f12");
    cx.run_until_parked();
    assert_eq!(TOGGLED.get().0, 1);
    shortcuts(cx);
    assert!(cx.debug_bounds("global-key-stands").is_some());
    let hub = shell.read_with(cx, |s, _| s.hub().clone());
    hub.update(cx, |h, cx| {
        h.settings.keys = false;
        cx.notify();
    });
    assert_eq!(stands(cx), State::ShortcutsOff);
    assert!(asked.borrow().is_empty());
}

#[test]
fn settings_says_how_the_global_key_stands() {
    let f12 = || key("ctrl+shift+f12");
    for (state, words) in [
        (State::Off, None),
        (State::Asked(f12()), None),
        (State::ShortcutsOff, Some("Off with shortcuts")),
        (State::Held(f12()), Some("Works in every program")),
        (
            State::Taken(f12()),
            Some("Another program has Ctrl+Shift+F12; it works only inside Swarm"),
        ),
        (
            State::Refused(f12()),
            Some("The system did not give Swarm Ctrl+Shift+F12; it works only inside Swarm"),
        ),
        (
            State::Unavailable("Wayland"),
            Some("Works only inside Swarm on Wayland"),
        ),
    ] {
        assert_eq!(state.words().as_deref(), words);
    }
}
