//! The keyboard (CHROTE's keys/chords.ts and useAppChords.ts). A focused
//! terminal gets every key, so by default Ahjo takes only keys a program
//! loses nothing by: Ctrl+Shift and a letter, which a terminal sends as the
//! same byte as Ctrl and the letter, so the program still has the key
//! without Shift; and Ctrl with a digit, Tab, a function key or `,`. No
//! default takes Alt, which is the shell's word keys and many programs' own
//! (Alt+B, Alt+F, Alt+P), nor plain Ctrl and a letter (Ctrl+B is tmux's,
//! Ctrl+C, Ctrl+R and Ctrl+J are the shell's). The user may choose those in
//! `keys.toml` ([`crate::keymap`]). AltGr arrives as Ctrl+Alt on Windows,
//! which a Finnish layout needs for `@`, `$`, `{` and `}`, so no chord ever
//! has both. Keys off means nothing is taken, except the keys panel's own
//! key, the way back. The letters are the ones games use: M the map
//! (Overview), J the journal (Issues), I the inventory (Files), K the keys.
//!
//! [`route`] is the one decision every key passes: the shell only carries
//! out its verdict.

use crate::keymap::{Combo, Mods};
use gpui::{App, Window};
use std::borrow::Cow;
use std::rc::Rc;

/// What a chord does.
pub type Run = Rc<dyn Fn(&mut Window, &mut App)>;

/// A chord a page or the shell registers: its keys, what the keys panel
/// calls it, and what it does.
#[derive(Clone)]
pub struct Chord {
    /// The keys that run it; the first is the one the panel shows first.
    /// None: it is listed and run from the keys panel only.
    pub keys: Vec<Combo>,
    /// Its name in `keys.toml`, by which the user changes its keys. None:
    /// they are fixed.
    pub id: Option<Cow<'static, str>>,
    /// The group whose modifiers it follows there.
    pub group: Option<&'static str>,
    pub label: String,
    /// What Settings calls it, when the label says how it stands now.
    pub name: Option<String>,
    pub run: Run,
    /// Live while any page shows, not only its own.
    pub everywhere: bool,
    /// A key the page takes itself while it has the keyboard, as written
    /// ("V", "N"): listed in the keys panel with the page's chords, and run
    /// from there by a click.
    pub on_page: Option<&'static str>,
    /// Its keys are the page's own while it shows: they reach the page
    /// rather than an app chord on the same keys.
    pub page_takes: bool,
    /// It answers its keys with shortcuts off too: the way back.
    pub keys_off: bool,
    /// It takes a picture of the window, so the keys panel it is picked in
    /// must be off the screen before it runs.
    pub pictures: bool,
    /// The system hands its key over whichever program has the keyboard
    /// ([`crate::global_key`]).
    pub global: bool,
    /// It opens the panel's content of this name (`<page>/<name>`), which
    /// the panel's plus lists under these words.
    pub opens: Option<(String, String)>,
}

impl Chord {
    pub fn new(label: impl Into<String>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self {
            keys: vec![],
            id: None,
            group: None,
            label: label.into(),
            name: None,
            run: Rc::new(run),
            everywhere: false,
            on_page: None,
            page_takes: false,
            keys_off: false,
            pictures: false,
            global: false,
            opens: None,
        }
    }

    /// A key the page takes itself while it has the keyboard (`keys` as
    /// the panel shows it, "V"): the panel lists it so every key of the
    /// page is found in one place.
    pub fn on_page(
        keys: &'static str,
        label: impl Into<String>,
        run: impl Fn(&mut Window, &mut App) + 'static,
    ) -> Self {
        let mut c = Self::new(label, run);
        c.on_page = Some(keys);
        c
    }

    /// It opens the panel's content `name` (`<page>/<name>`), listed under
    /// the panel's plus as `label`.
    pub fn opens(mut self, name: impl Into<String>, label: impl Into<String>) -> Self {
        self.opens = Some((name.into(), label.into()));
        self
    }

    /// Live while any page shows: it brings its own page forward itself.
    pub fn everywhere(mut self) -> Self {
        self.everywhere = true;
        self
    }

    /// The user may change its keys, under this name in `keys.toml`. A
    /// name is a contract with the file: it does not change.
    pub fn id(mut self, id: impl Into<Cow<'static, str>>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Settings calls it `name`, whatever its label says now.
    pub fn named(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Its modifiers are those of this group, unless it has its own keys.
    pub fn group(mut self, group: &'static str) -> Self {
        self.group = Some(group);
        self
    }

    /// Ctrl+Shift and `key`.
    pub fn ctrl_shift(mut self, key: &str) -> Self {
        self.keys.push(Combo::new(Mods::CTRL_SHIFT, key));
        self
    }

    /// Ctrl and `key`, which is never a letter: by default Ctrl and a
    /// letter is the program's.
    pub fn ctrl(mut self, key: &str) -> Self {
        assert!(
            !(key.len() == 1 && key.chars().all(|c| c.is_ascii_alphabetic())),
            "Ctrl+{key} is the program's; a chord on a letter takes Ctrl+Shift"
        );
        self.keys.push(Combo::new(Mods::CTRL, key));
        self
    }

    /// Its keys reach the page, which takes them itself, rather than an
    /// app chord on the same keys while the page shows.
    pub fn taken_by_page(mut self) -> Self {
        self.page_takes = true;
        self
    }

    /// It answers with shortcuts off too.
    pub fn with_keys_off(mut self) -> Self {
        self.keys_off = true;
        self
    }

    /// It takes a picture of the window: picked in the keys panel, it runs
    /// once the window shows without that panel.
    pub fn pictures(mut self) -> Self {
        self.pictures = true;
        self
    }

    /// The app asks the system for its key, to hear it whichever program
    /// has the keyboard.
    pub fn global(mut self) -> Self {
        self.global = true;
        self
    }

    /// It works on every page the same, so no page's own key may hide it:
    /// the way back to the others, and what each surface takes for itself.
    /// `apps`: the app declares it, not a page.
    pub(crate) fn everywhere_alike(&self, apps: bool) -> bool {
        self.global || (apps && (self.keys_off || self.page_takes))
    }

    /// Whether one key could run both.
    pub fn clashes(&self, other: &Chord) -> bool {
        self.keys
            .iter()
            .any(|a| other.keys.iter().any(|b| a.overlaps(b)))
            || (self.on_page.is_some() && self.on_page == other.on_page)
    }
}

/// A key as the platform reports it: `key` is the layout's key name in
/// lower case ("a", "=", "+", "enter", "tab"), `ch` the character it types.
/// `shift` is whether Shift is held: the platforms drop it from a key
/// whose shifted character they report instead (Ctrl+Shift+2 as Ctrl+@).
#[derive(Clone, Debug, Default)]
pub struct KeyLike {
    pub key: String,
    pub ch: Option<String>,
    pub alt: bool,
    pub ctrl: bool,
    pub shift: bool,
    pub platform: bool,
    /// The key is held and this is its repeat, not a press.
    pub repeat: bool,
}

impl KeyLike {
    /// The key a key-down event reports.
    pub fn of(e: &gpui::KeyDownEvent) -> Self {
        Self {
            repeat: e.is_held,
            ..Self::of_stroke(&e.keystroke)
        }
    }

    /// A key on its own.
    pub fn of_stroke(k: &gpui::Keystroke) -> Self {
        Self {
            key: k.key.clone(),
            ch: k.key_char.clone(),
            alt: k.modifiers.alt,
            ctrl: k.modifiers.control,
            shift: k.modifiers.shift,
            platform: k.modifiers.platform,
            repeat: false,
        }
    }

    /// The key a key-down event reports, Shift as the window holds it.
    pub fn held(e: &gpui::KeyDownEvent, window: &Window) -> Self {
        let mut k = Self::of(e);
        k.shift |= window.modifiers().shift;
        k
    }
}

/// A chord as the keys panel lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Which chord, in the order they were registered.
    pub chord: usize,
    /// Key caps for the echo, modifier first: the keys that ran it, or its
    /// first.
    pub caps: Vec<String>,
    /// Every key that runs it, as the panel writes them.
    pub keys: String,
    pub label: String,
}

fn row(i: usize, c: &Chord) -> Row {
    let caps = match (c.keys.first(), c.on_page) {
        (Some(k), _) => k.caps(),
        (None, Some(keys)) => vec![keys.to_string()],
        (None, None) => vec![],
    };
    let keys = if c.keys.is_empty() {
        caps.join("+")
    } else {
        c.keys
            .iter()
            .map(Combo::words)
            .collect::<Vec<_>>()
            .join(" or ")
    };
    Row {
        chord: i,
        caps,
        keys,
        label: c.label.clone(),
    }
}

/// The chords as their keys work: a key a later chord also takes (the
/// shown page's own, which [`direct`] picks) is dropped from the earlier
/// one, so every key the keys panel lists has one meaning. A chord left
/// with no key is run from the panel.
pub fn as_they_work(mut chords: Vec<Chord>) -> Vec<Chord> {
    for i in 0..chords.len() {
        let (mine, later) = chords.split_at_mut(i + 1);
        let c = &mut mine[i];
        c.keys
            .retain(|k| !later.iter().any(|l| l.keys.iter().any(|o| k.overlaps(o))));
    }
    chords
}

/// Every chord in scope, for the keys panel, in the order registered.
pub fn rows(chords: &[Chord]) -> Vec<Row> {
    chords.iter().enumerate().map(|(i, c)| row(i, c)).collect()
}

/// The chord a key runs, with the keys it was typed with, or `None` if the
/// key belongs to the page. Of two chords on one key, the later registered
/// wins.
pub fn direct(k: &KeyLike, chords: &[Chord]) -> Option<(usize, Vec<String>)> {
    let i = chords
        .iter()
        .rposition(|c| c.keys.iter().any(|keys| keys.matches(k)))?;
    let keys = chords[i].keys.iter().find(|keys| keys.matches(k))?;
    Some((i, keys.caps()))
}

/// What the app's keyboard is doing when a key arrives.
#[derive(Clone, Copy, Debug)]
pub struct Keyboard {
    /// Keys on: chords are the app's.
    pub on: bool,
    /// A layer is open, so Escape is its.
    pub surfaces: bool,
    /// The top layer keeps Escape for its content (a terminal's program),
    /// so Shift+Escape closes it, wherever focus is.
    pub kept: bool,
}

/// What becomes of a key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Escape: the top layer closes.
    Dismiss,
    Direct(Row),
    /// The focused control's, or the page's.
    Pass,
}

/// The one decision for every key, wherever focus is.
pub fn route(k: &KeyLike, s: &Keyboard, chords: &[Chord]) -> Verdict {
    let plain = !k.alt && !k.ctrl && !k.shift && !k.platform;
    if plain && k.key == "escape" && s.surfaces {
        return Verdict::Dismiss;
    }
    let only_shift = k.shift && !k.alt && !k.ctrl && !k.platform;
    if only_shift && k.key == "escape" && s.kept {
        return Verdict::Dismiss;
    }
    match direct(k, chords) {
        Some((i, _)) if chords[i].page_takes => Verdict::Pass,
        Some((i, caps)) if s.on || chords[i].keys_off => Verdict::Direct(Row {
            caps,
            ..row(i, &chords[i])
        }),
        _ => Verdict::Pass,
    }
}

/// Rows whose label or keys hold every word typed, in any order, a
/// slipped letter forgiven; best first, in the table's order with nothing
/// typed.
pub fn filter(list: &[Row], query: &str) -> Vec<Row> {
    crate::text::fuzzy::filter(query, list, |r| vec![r.label.clone(), r.keys.clone()])
        .into_iter()
        .map(|found| list[found.index].clone())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chords of the shapes pages register: Ctrl and a digit, Ctrl+Shift
    /// and a letter, one key with and without Shift, a key layouts type
    /// differently, a chord with two keys, the way back, and a page's own.
    fn table() -> Vec<Chord> {
        let c = |label: &str| Chord::new(label, |_, _| {});
        let mut list: Vec<Chord> = ["1", "2", "3", "4", "5", "6"]
            .into_iter()
            .map(|n| c(&format!("Tab {n}")).ctrl(n))
            .collect();
        list.extend([
            c("Every shortcut").ctrl_shift("k").with_keys_off(),
            c("Shortcuts off"),
            c("Next window").ctrl("tab"),
            c("Previous window").ctrl_shift("tab"),
            c("Add a window").ctrl_shift("+"),
            c("Remove a window").ctrl_shift("-"),
            c("Launcher").ctrl_shift("n"),
            c("View 2").ctrl_shift("2"),
            c("Settings").ctrl("f9").ctrl(","),
        ]);
        list
    }

    fn ctrl(key: &str, ch: &str, shift: bool) -> KeyLike {
        KeyLike {
            key: key.into(),
            ch: (!ch.is_empty()).then(|| ch.into()),
            ctrl: true,
            shift,
            ..Default::default()
        }
    }

    fn alt(key: &str, ch: &str, shift: bool) -> KeyLike {
        KeyLike {
            key: key.into(),
            ch: Some(ch.into()),
            alt: true,
            shift,
            ..Default::default()
        }
    }

    fn bare(key: &str, ch: &str) -> KeyLike {
        KeyLike {
            key: key.into(),
            ch: Some(ch.into()),
            ..Default::default()
        }
    }

    const KEYBOARD: Keyboard = Keyboard {
        on: true,
        surfaces: false,
        kept: false,
    };

    fn label(k: &KeyLike, t: &[Chord]) -> Option<String> {
        match route(k, &KEYBOARD, t) {
            Verdict::Direct(r) => Some(r.label),
            _ => None,
        }
    }

    #[test]
    fn ctrl_shift_chords_find_their_chord() {
        let t = table();
        let got = |k: KeyLike| label(&k, &t);
        assert_eq!(got(ctrl("n", "", true)).as_deref(), Some("Launcher"));
        assert_eq!(got(ctrl("N", "", true)).as_deref(), Some("Launcher"));
        assert_eq!(got(ctrl("tab", "", false)).as_deref(), Some("Next window"));
        assert_eq!(
            got(ctrl("tab", "", true)).as_deref(),
            Some("Previous window")
        );
        assert_eq!(got(ctrl("2", "", false)).as_deref(), Some("Tab 2"));
        // The platforms report Ctrl+Shift+2 as the layout's character,
        // Shift held: " on a Finnish keyboard, @ on a US one.
        assert_eq!(got(ctrl("\"", "\"", true)).as_deref(), Some("View 2"));
        assert_eq!(got(ctrl("@", "@", true)).as_deref(), Some("View 2"));
        assert_eq!(got(ctrl("2", "", true)).as_deref(), Some("View 2"));
        // Ctrl+Shift and the Plus key: + on a US keyboard, ? on a Finnish.
        assert_eq!(got(ctrl("+", "+", true)).as_deref(), Some("Add a window"));
        assert_eq!(got(ctrl("?", "?", true)).as_deref(), Some("Add a window"));
        assert_eq!(got(ctrl("=", "=", true)).as_deref(), Some("Add a window"));
        assert_eq!(
            got(ctrl("_", "_", true)).as_deref(),
            Some("Remove a window")
        );
        // Two keys, one chord.
        assert_eq!(got(ctrl("f9", "", false)).as_deref(), Some("Settings"));
        assert_eq!(got(ctrl(",", ",", false)).as_deref(), Some("Settings"));
        let Verdict::Direct(r) = route(&ctrl(",", ",", false), &KEYBOARD, &t) else {
            panic!("Ctrl+, is Settings");
        };
        assert_eq!(r.caps, ["Ctrl", ","], "the keys typed, for the echo");
        assert_eq!(r.keys, "Ctrl+F9 or Ctrl+,");
    }

    #[test]
    fn zoom_and_plain_ctrl_keys_stay_where_they_were() {
        let t = table();
        // Ctrl and the Plus key, Ctrl+= and Ctrl+- zoom; no chord has them.
        for k in [
            ctrl("+", "+", false),
            ctrl("=", "=", false),
            ctrl("-", "-", false),
            ctrl("0", "", false),
        ] {
            assert_eq!(route(&k, &KEYBOARD, &t), Verdict::Pass, "{k:?}");
        }
        // Ctrl and a letter is the program's: Ctrl+B is tmux's prefix,
        // Ctrl+N the shell's next line.
        for key in ["b", "n", "k", "c", "r", "j"] {
            assert_eq!(route(&ctrl(key, "", false), &KEYBOARD, &t), Verdict::Pass);
        }
        // An unbound Ctrl+Shift letter goes on to the terminal.
        assert_eq!(route(&ctrl("x", "", true), &KEYBOARD, &t), Verdict::Pass);
    }

    #[test]
    #[should_panic(expected = "the program's")]
    fn a_chord_on_plain_ctrl_and_a_letter_is_refused() {
        let _ = Chord::new("Mine", |_, _| {}).ctrl("b");
    }

    #[test]
    fn every_alt_key_is_the_programs_by_default() {
        let t = table();
        // Alt+B and Alt+F are the shell's word keys, Alt+P Claude Code's
        // model switch; the old Alt chords are gone with them.
        for key in ["b", "f", "p", "n", "k", "1", "2", "+", "-", "tab", "enter"] {
            for shift in [false, true] {
                assert_eq!(
                    route(&alt(key, key, shift), &KEYBOARD, &t),
                    Verdict::Pass,
                    "Alt+{key} shift={shift}"
                );
            }
        }
    }

    #[test]
    fn a_chord_the_user_put_on_alt_answers_there_and_nowhere_else() {
        let mut t = table();
        let launcher = t.iter().position(|c| c.label == "Launcher").unwrap();
        t[launcher].keys = vec![Combo::new(Mods::ALT, "n")];
        assert_eq!(
            label(&alt("n", "n", false), &t).as_deref(),
            Some("Launcher")
        );
        assert_eq!(label(&alt("n", "n", true), &t), None);
        // The key it had is the terminal's.
        assert_eq!(label(&ctrl("n", "", true), &t), None);
        // AltGr still types, whatever is on Alt.
        let altgr = KeyLike {
            ctrl: true,
            ..alt("n", "n", false)
        };
        assert_eq!(label(&altgr, &t), None);
        // A digit is found by what the layout types with Shift, and only
        // then.
        let view = t.iter().position(|c| c.label == "View 2").unwrap();
        t[view].keys = vec![Combo::parse("alt+shift+2").unwrap()];
        assert_eq!(label(&alt("\"", "\"", true), &t).as_deref(), Some("View 2"));
        t[view].keys = vec![Combo::parse("alt+2").unwrap()];
        assert_eq!(label(&alt("2", "2", false), &t).as_deref(), Some("View 2"));
        assert_eq!(label(&alt("\"", "\"", true), &t), None);
    }

    #[test]
    fn altgr_on_a_finnish_layout_types_into_the_terminal() {
        let t = table();
        // Windows reports AltGr as Ctrl+Alt: @ { [ ] } \ $ on 2 7 8 9 0 + 4.
        let finnish = [
            ("2", "@"),
            ("7", "{"),
            ("8", "["),
            ("9", "]"),
            ("0", "}"),
            ("+", "\\"),
            ("4", "$"),
        ];
        for (key, ch) in finnish {
            for shift in [false, true] {
                let altgr = KeyLike {
                    ctrl: true,
                    ..alt(key, ch, shift)
                };
                assert_eq!(route(&altgr, &KEYBOARD, &t), Verdict::Pass, "AltGr+{key}");
            }
            // X11 reports the character with no Alt at all.
            assert_eq!(route(&bare(key, ch), &KEYBOARD, &t), Verdict::Pass);
        }
    }

    #[test]
    fn keys_off_leaves_every_key_to_the_terminal_but_the_way_back() {
        let t = table();
        let off = Keyboard {
            on: false,
            ..KEYBOARD
        };
        assert_eq!(route(&ctrl("n", "", true), &off, &t), Verdict::Pass);
        assert_eq!(route(&ctrl("1", "", false), &off, &t), Verdict::Pass);
        assert_eq!(route(&ctrl("tab", "", false), &off, &t), Verdict::Pass);
        assert!(matches!(
            route(&ctrl("k", "", true), &off, &t),
            Verdict::Direct(r) if r.label == "Every shortcut"
        ));
        // An open layer still closes on Escape.
        let open = Keyboard {
            surfaces: true,
            ..off
        };
        assert_eq!(route(&bare("escape", ""), &open, &t), Verdict::Dismiss);
    }

    #[test]
    fn a_page_key_is_listed_and_left_to_the_page() {
        let mut t = table();
        t.push(Chord::on_page("V", "Layout", |_, _| {}));
        t.push(Chord::on_page("N", "New prompt", |_, _| {}));
        let rows = rows(&t);
        let v = rows.iter().find(|r| r.label == "Layout").unwrap();
        assert_eq!(v.caps, ["V"], "listed with the key the page takes");
        assert_eq!(route(&bare("v", "v"), &KEYBOARD, &t), Verdict::Pass);
        let (layout, new) = (&t[t.len() - 2], &t[t.len() - 1]);
        assert!(!layout.clashes(new));
        assert!(layout.clashes(&Chord::on_page("V", "Other", |_, _| {})));
        assert!(!t[0].clashes(layout));
    }

    #[test]
    fn a_page_shown_keeps_its_own_keys() {
        let mut t = table();
        // The Files page's Ctrl+Tab switches its file tabs while it shows.
        t.push(
            Chord::new("Switch file tabs", |_, _| {})
                .ctrl("tab")
                .taken_by_page(),
        );
        assert_eq!(route(&ctrl("tab", "", false), &KEYBOARD, &t), Verdict::Pass);
        assert_eq!(
            label(&ctrl("tab", "", true), &t).as_deref(),
            Some("Previous window")
        );
        assert!(
            t[t.len() - 1].clashes(&t[8]),
            "the same keys as Next window"
        );
    }

    #[test]
    fn escape_reaches_the_terminal_only_when_nothing_is_open() {
        let t = table();
        let open = Keyboard {
            surfaces: true,
            ..KEYBOARD
        };
        assert_eq!(route(&bare("escape", ""), &open, &t), Verdict::Dismiss);
        assert_eq!(route(&bare("escape", ""), &KEYBOARD, &t), Verdict::Pass);
        let shifted = KeyLike {
            shift: true,
            ..bare("escape", "")
        };
        assert_eq!(route(&shifted, &open, &t), Verdict::Pass);
    }

    #[test]
    fn shift_escape_closes_a_layer_that_keeps_escape_wherever_focus_is() {
        let t = table();
        // Peek on top: plain Escape is its program's, Shift+Escape closes it.
        let peek = Keyboard {
            kept: true,
            ..KEYBOARD
        };
        let shifted = KeyLike {
            shift: true,
            ..bare("escape", "")
        };
        assert_eq!(route(&bare("escape", ""), &peek, &t), Verdict::Pass);
        assert_eq!(route(&shifted, &peek, &t), Verdict::Dismiss);
        // Keys off do not stop the way out.
        let off = Keyboard { on: false, ..peek };
        assert_eq!(route(&shifted, &off, &t), Verdict::Dismiss);
    }

    #[test]
    fn a_key_the_shown_page_takes_is_listed_once() {
        let c = |label: &str| Chord::new(label, |_, _| {});
        let listed = as_they_work(vec![
            c("Find a file").ctrl_shift("o").everywhere(),
            c("Settings").ctrl("f9").ctrl(","),
            c("Go to a symbol").ctrl_shift("o").taken_by_page(),
            c("Comma").ctrl(","),
        ]);
        let keys: Vec<String> = rows(&listed).into_iter().map(|r| r.keys).collect();
        assert_eq!(keys, ["", "Ctrl+F9", "Ctrl+Shift+O", "Ctrl+,"]);
    }

    #[test]
    fn the_panel_lists_in_order_and_filters_by_words() {
        let r = rows(&table());
        assert_eq!(r[0].label, "Tab 1");
        assert_eq!(r[0].keys, "Ctrl+1");
        assert_eq!(filter(&r, "window add").len(), 1);
        assert_eq!(filter(&r, "ctrl shift tab").len(), 1);
        let off = r.iter().find(|r| r.label == "Shortcuts off").unwrap();
        assert!(off.caps.is_empty(), "run from the panel only");
    }
}
