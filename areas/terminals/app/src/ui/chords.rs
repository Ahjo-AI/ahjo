//! The page's chords, CHROTE's terminal chords: the tabs, the windows, the
//! launcher, the rail, Send, Overview and the scrollback search. They are
//! live from every page and bring the terminals forward where they act.

use super::page::Terminals;
use super::surface::{self, Surface};
use crate::store::sessions::{self, Key};
use ahjo_app_kit::chords::Chord;
use ahjo_app_kit::keymap::group::{PANELS, SESSIONS, TABS, VIEWS};
use ahjo_app_kit::widgets::field;
use gpui::{Context, WeakEntity, Window};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    Tab(usize),
    NextWindow,
    PreviousWindow,
    AddWindow,
    RemoveWindow,
    SearchSessions,
    Launcher,
    QuickShell,
    Sessions,
    Send,
    Overview,
    Find,
    Reported,
    /// The focused window's menu, for the keyboard.
    Menu,
    /// The view on a number key: shown, or kept there if it is free.
    View(u8),
}

/// Every chord acting on `page`, its `tabs` first, as CHROTE lists them.
fn chords(page: &WeakEntity<Terminals>, tabs: usize) -> Vec<Chord> {
    let chord = |label: &str, action: Action| {
        let page = page.clone();
        Chord::new(label, move |window, cx| {
            let _ = page.update(cx, |p, cx| p.run(action, window, cx));
        })
        .everywhere()
    };
    let mut all: Vec<Chord> = TAB_KEYS
        .iter()
        .enumerate()
        .map(|(i, key)| {
            let label = if i < tabs {
                format!("Sessions tab {}", i + 1)
            } else {
                format!("Sessions tab {} (not open)", i + 1)
            };
            chord(&label, Action::Tab(i))
                .named(format!("Sessions tab {}", i + 1))
                .ctrl(key)
                .id(format!("tab.{key}"))
                .group(TABS)
        })
        .collect();
    // The letters games use: M the map, Space to what calls for you, E
    // the menu of what is in front of you.
    all.extend([
        chord("Next window", Action::NextWindow)
            .ctrl("tab")
            .id("window.next"),
        chord("Previous window", Action::PreviousWindow)
            .ctrl_shift("tab")
            .id("window.previous"),
        // The Plus key types + on a US keyboard with Shift, and ? on a
        // Finnish one; Ctrl and the Plus key alone is the zoom.
        chord("Add a window", Action::AddWindow)
            .ctrl_shift("+")
            .id("window.add"),
        chord("Remove the last empty window", Action::RemoveWindow)
            .ctrl_shift("-")
            .id("window.remove"),
        chord(
            "Find a session by name; Enter peeks the match",
            Action::SearchSessions,
        )
        .ctrl_shift("p")
        .id("sessions.search")
        .named("Find a session")
        .group(SESSIONS),
        chord(
            "Launcher in the focused window, or over another page",
            Action::Launcher,
        )
        .ctrl_shift("n")
        .id("sessions.launcher")
        .named("Launcher")
        .group(SESSIONS),
        chord(
            "Quick shell (terminal) beside this window, or in Peek",
            Action::QuickShell,
        )
        .ctrl_shift("t")
        .id("sessions.shell")
        .named("Quick shell")
        .group(SESSIONS),
        chord("Sessions panel", Action::Sessions)
            .ctrl_shift("s")
            .id("sessions.panel")
            .group(PANELS),
        chord("Send from the focused session", Action::Send)
            .ctrl_shift("enter")
            .id("sessions.send")
            .named("Send")
            .group(SESSIONS),
        chord("Overview of every session", Action::Overview)
            .ctrl_shift("m")
            .id("sessions.overview")
            .named("Overview")
            .group(SESSIONS),
        chord("Find text in every session's output", Action::Find)
            .ctrl_shift("f")
            .id("sessions.find")
            .named("Find in output")
            .group(SESSIONS),
        chord("Go to the session that asks or reported", Action::Reported)
            .ctrl_shift("space")
            .id("sessions.reported")
            .named("Session that asks")
            .group(SESSIONS),
        chord("Menu of the focused window", Action::Menu)
            .ctrl_shift("e")
            .id("sessions.menu")
            .named("Window menu")
            .group(SESSIONS),
    ]);
    // Views on Ctrl+Shift and a digit, as an RTS keeps control groups:
    // Ctrl and a digit are the tabs.
    for key in 1..=crate::store::views::VIEW_KEYS {
        all.push(
            chord(
                &format!("View {key}: show it, or keep this tab there"),
                Action::View(key),
            )
            .ctrl_shift(&key.to_string())
            .id(super::views::view_id(key))
            .named(format!("View {key}"))
            .group(VIEWS),
        );
    }
    // Peek keeps Escape for the program in it; Shift+Esc closes it from
    // anywhere on the page (the kit's dismissal).
    let peek = page.clone();
    all.push(
        Chord::on_page("Shift+Esc", "Close Peek", move |_, cx| {
            let _ = peek.update(cx, |p, cx| p.close(surface::PEEK, cx));
        })
        .everywhere(),
    );
    all
}

/// The keys of the tabs, Ctrl+1 to Ctrl+6.
const TAB_KEYS: [&str; crate::store::workspace::MAX_TABS] = ["1", "2", "3", "4", "5", "6"];

impl Terminals {
    /// Every chord of the page.
    pub fn chord_list(&self) -> Vec<Chord> {
        chords(&self.me, self.settings.workspace.shown_tabs().len())
    }

    pub fn run(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let ws = &mut self.settings.workspace;
        match action {
            Action::Tab(i) => {
                if i >= ws.count {
                    return;
                }
                if ws.show_tab(i) {
                    self.histories.clear();
                }
                self.sizing.shown_by_user();
                self.host.show(cx);
                // Once the page shows: it closes what was open before it.
                cx.defer_in(window, |s, window, cx| {
                    if let Some(ask) = s.host.take_offer(cx) {
                        ahjo_app_kit::Page::take_offer(s, ask, window, cx);
                    }
                });
            }
            Action::NextWindow => ws.focus_step(1),
            Action::PreviousWindow => ws.focus_step(-1),
            Action::AddWindow => {
                if !ws.add_window() {
                    self.report("Eight windows is the most a tab holds.", false, None);
                }
            }
            Action::RemoveWindow => {
                if ws.remove_empty_window() {
                    self.histories.clear();
                } else {
                    self.report(
                        "No empty window to remove; a window's own menu offers Close window.",
                        false,
                        None,
                    );
                }
            }
            Action::Menu => {
                self.host.show(cx);
                self.focused_menu(cx);
                return;
            }
            Action::View(key) => {
                self.view_key(key, cx);
                return;
            }
            // From another page both start a session in Peek there, so the
            // user stays where they were (desk AH138).
            Action::QuickShell => self.quick_shell(cx),
            Action::Launcher => {
                // The launcher starts where the focused window's session runs.
                let near = ws.shown(ws.focus).map(|b| b.key.node.clone());
                if !self.shown {
                    self.open_start(near, window, cx);
                    return;
                }
                // An empty window here, else a new one, else a new tab: the
                // windows full of sessions stay as they are.
                let room = |ws: &mut crate::store::workspace::Workspace| match ws.empty_window() {
                    Some(w) => {
                        ws.focus = w;
                        Some(w)
                    }
                    None if ws.add_window() && ws.windows()[ws.focus].is_empty() => Some(ws.focus),
                    None => None,
                };
                let mut new_tab = false;
                let opened = room(ws).or_else(|| {
                    let back = ws.active;
                    if !ws.add_tab() {
                        return None;
                    }
                    new_tab = true;
                    room(ws).or_else(|| {
                        // The tab shown again was full too.
                        new_tab = false;
                        ws.close_tab(ws.active);
                        ws.show_tab(back);
                        None
                    })
                });
                if new_tab {
                    self.histories.clear();
                    self.sync(cx);
                }
                match opened {
                    Some(w) => {
                        let l = self.launchers[w].clone();
                        l.update(cx, |l, cx| {
                            if let Some(node) = &near {
                                l.point_at(node, cx);
                            }
                            l.focus_first(window, cx);
                        });
                    }
                    None => self.report(
                        "Every tab is full; close a tab or remove a window to launch.",
                        false,
                        None,
                    ),
                }
                self.save(cx);
                cx.notify();
                return;
            }
            Action::Sessions => {
                let open = self.host.side_open(cx);
                self.host.set_side_open(!open, cx);
                return;
            }
            Action::SearchSessions => {
                self.host.set_side_open(true, cx);
                self.host.show(cx);
                self.rail_search
                    .update(cx, |f, cx| f.set(&f.text.clone(), true, cx));
                field::focus(&self.rail_search, window, cx);
                self.save(cx);
                cx.notify();
                return;
            }
            Action::Send => {
                if let Some(source) = self.focused_key() {
                    self.open_send(source, window, cx);
                } else {
                    self.open_send_with(None, None, window, cx);
                }
                return;
            }
            Action::Overview => {
                if self.is_open(surface::OVERVIEW, cx) {
                    self.close(surface::OVERVIEW, cx);
                } else {
                    self.open(Surface::Overview, window, cx);
                }
                return;
            }
            Action::Reported => {
                match sessions::next_news(&self.fleet.all, self.focused_key().as_ref()) {
                    Some(s) => self.place(Key::of(s), window, cx),
                    None => self.report(
                        "No session asks for you, and no agent has reported since you looked.",
                        false,
                        None,
                    ),
                }
                return;
            }
            Action::Find => {
                if self.host.panel_has_keys(surface::FIND, window, cx) {
                    self.host.put_panel_away(cx);
                } else {
                    self.show_in_panel(surface::FIND, window, cx);
                }
                return;
            }
        }
        self.sync(cx);
        self.save(cx);
        if !self.host.has_open(cx) && self.shown {
            window.focus(&self.term_focus, cx);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_app_kit::chords::{KeyLike, Keyboard, Verdict, filter, route, rows};

    fn ctrl(key: &str, ch: &str, shift: bool) -> KeyLike {
        KeyLike {
            key: key.into(),
            ch: (!ch.is_empty()).then(|| ch.into()),
            ctrl: true,
            shift,
            ..Default::default()
        }
    }

    const ON: Keyboard = Keyboard {
        on: true,
        surfaces: false,
        kept: false,
    };

    fn label(k: &KeyLike, all: &[Chord]) -> Option<String> {
        match route(k, &ON, all) {
            Verdict::Direct(r) => Some(r.label),
            _ => None,
        }
    }

    /// The map chosen on the desk (AH63): Ctrl and a digit or Tab, Ctrl+Shift
    /// and the letter a game uses. `None` is the program's or another
    /// page's. Issues owns J and R, Files I and O, the Brain B, the plugin
    /// panel U, the shell K and the pages' function keys.
    #[test]
    fn every_key_of_the_map_has_its_chord() {
        let all = chords(&WeakEntity::new_invalid(), 6);
        let map = [
            ("tab", false, Some("Next window")),
            ("tab", true, Some("Previous window")),
            ("+", true, Some("Add a window")),
            // The Plus key with Shift on a Finnish keyboard.
            ("?", true, Some("Add a window")),
            ("_", true, Some("Remove the last empty window")),
            (
                "p",
                true,
                Some("Find a session by name; Enter peeks the match"),
            ),
            (
                "n",
                true,
                Some("Launcher in the focused window, or over another page"),
            ),
            ("s", true, Some("Sessions panel")),
            ("enter", true, Some("Send from the focused session")),
            ("m", true, Some("Overview of every session")),
            ("f", true, Some("Find text in every session's output")),
            (
                "space",
                true,
                Some("Go to the session that asks or reported"),
            ),
            ("e", true, Some("Menu of the focused window")),
            ("2", false, Some("Sessions tab 2")),
            ("6", false, Some("Sessions tab 6")),
            // Ctrl and the Plus key, Ctrl+- and Ctrl+0 are the zoom's.
            ("+", false, None),
            ("-", false, None),
            ("0", false, None),
            ("enter", false, None),
            ("space", false, None),
            ("c", true, None),
        ];
        for (key, shift, want) in map {
            let got = label(&ctrl(key, "", shift), &all);
            assert_eq!(got.as_deref(), want, "Ctrl+{key} shift={shift}");
        }
        // Ctrl and a letter is the program's, every one of them.
        for key in 'a'..='z' {
            let key = key.to_string();
            assert_eq!(label(&ctrl(&key, "", false), &all), None, "Ctrl+{key}");
        }
    }

    /// Ctrl+Shift and a digit reach the app as the digit's shifted
    /// character, the layout's own, Shift held: each view takes its
    /// Finnish and its US one, and none of them is another chord's.
    #[test]
    fn views_answer_ctrl_shift_and_a_digit_on_either_layout() {
        let all = chords(&WeakEntity::new_invalid(), 6);
        let view = |key: &str, shift| {
            label(&ctrl(key, key, shift), &all).map(|l| l.split(':').next().unwrap().to_string())
        };
        for (ch, want) in [
            ("!", "View 1"),
            ("\"", "View 2"),
            ("@", "View 2"),
            ("¤", "View 4"),
            ("$", "View 4"),
            ("&", "View 6"),
            ("/", "View 7"),
            ("(", "View 8"),
            (")", "View 9"),
            ("9", "View 9"),
        ] {
            assert_eq!(view(ch, true).as_deref(), Some(want), "Ctrl+Shift+{ch}");
        }
        // Without Shift, a digit is a tab and the characters are the
        // program's (Ctrl+/ is undo in Emacs and readline).
        assert_eq!(view("2", false).as_deref(), Some("Sessions tab 2"));
        assert_eq!(view("/", false), None);
        let nine = rows(&all)
            .into_iter()
            .find(|r| r.label.starts_with("View 9"))
            .unwrap();
        assert_eq!(nine.caps, ["Ctrl", "Shift", "9"]);
    }

    #[test]
    fn a_tab_past_the_shown_ones_is_a_no_op_chord() {
        let all = chords(&WeakEntity::new_invalid(), 1);
        assert_eq!(
            label(&ctrl("2", "", false), &all).as_deref(),
            Some("Sessions tab 2 (not open)")
        );
        assert_eq!(rows(&all)[0].caps, ["Ctrl", "1"]);
    }

    #[test]
    fn the_panel_lists_tabs_first_and_filters_by_words() {
        let r = rows(&chords(&WeakEntity::new_invalid(), 3));
        assert_eq!(r[0].label, "Sessions tab 1");
        assert_eq!(filter(&r, "window add").len(), 1);
        let close = r.iter().find(|r| r.label == "Close Peek").expect("listed");
        assert_eq!(close.caps, ["Shift+Esc"]);
    }
}
