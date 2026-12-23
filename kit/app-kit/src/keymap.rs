//! Which keys run which action: what the pages declare, changed by the
//! user's `keys.toml`. A group's entry changes the modifiers of every
//! action in it; an action's own entry wins over its group's.
//!
//! ```toml
//! [groups]
//! panels = "alt"
//! [actions]
//! "plugins.panel" = "ctrl+shift+u"
//! "sessions.send" = ""              # no key
//! ```
//!
//! The whole map is resolved before it is checked ([`resolve`]), so two
//! actions may swap keys. An action that cannot follow its group, since its
//! key there is reserved or another's, stays on its default, with the
//! reason. Of any other two on one key, the user's own entry keeps it and
//! the other has no key and a [`Problem`]. This module holds no state and
//! reads no file.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use crate::chords::KeyLike;
use toml_edit::{DocumentMut, Item, Table, value};

/// The modifiers held with a key. Never Ctrl and Alt together, which is
/// how Windows reports AltGr, and never Shift alone, which is typing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl Mods {
    pub const CTRL: Mods = Mods {
        ctrl: true,
        alt: false,
        shift: false,
    };
    pub const CTRL_SHIFT: Mods = Mods {
        shift: true,
        ..Mods::CTRL
    };
    pub const ALT: Mods = Mods {
        ctrl: false,
        alt: true,
        shift: false,
    };

    /// Reads "ctrl+shift". The error says what is wrong with it.
    pub fn parse(text: &str) -> Result<Mods, String> {
        let mut mods = Mods::default();
        for part in text.split('+') {
            if !mods.add(part.trim()) {
                return Err(format!("\"{text}\" is not Ctrl, Alt or Shift"));
            }
        }
        if mods.ctrl && mods.alt {
            return Err("Ctrl+Alt is AltGr, which types characters".into());
        }
        if !mods.ctrl && !mods.alt {
            return Err("Shift alone types capitals".into());
        }
        Ok(mods)
    }

    fn add(&mut self, name: &str) -> bool {
        let held = match name.to_ascii_lowercase().as_str() {
            "ctrl" => &mut self.ctrl,
            "alt" => &mut self.alt,
            "shift" => &mut self.shift,
            _ => return false,
        };
        !std::mem::replace(held, true)
    }

    fn names(self) -> impl Iterator<Item = &'static str> + use<> {
        [
            (self.ctrl, "ctrl"),
            (self.alt, "alt"),
            (self.shift, "shift"),
        ]
        .into_iter()
        .filter_map(|(held, name)| held.then_some(name))
    }
}

/// A key with its modifiers, as the file writes it: "ctrl+shift+u".
/// `key` is the unshifted key in lower case ("u", "2", "plus", "f12").
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Combo {
    pub mods: Mods,
    pub key: String,
}

impl Combo {
    pub fn new(mods: Mods, key: &str) -> Self {
        Self {
            mods,
            key: canonical(key),
        }
    }

    /// Reads "ctrl+shift+u". The error says what is wrong with it.
    pub fn parse(text: &str) -> Result<Combo, String> {
        let (mods, key) = match text.rsplit_once('+') {
            // "ctrl++" is Ctrl and the Plus key.
            Some((mods, "")) => (mods.trim_end_matches('+'), "plus"),
            Some((mods, key)) => (mods, key.trim()),
            None => ("", text.trim()),
        };
        let key = canonical(key);
        if !known(&key) {
            return Err(format!("\"{text}\" names no key Ahjo knows"));
        }
        let mods = match mods {
            "" => Mods::default(),
            mods => Mods::parse(mods)?,
        };
        if mods == Mods::default() && !function_key(&key) {
            return Err(format!("{} alone is typing", cap(&key)));
        }
        Ok(Combo { mods, key })
    }

    /// The key pressed, as the file names it. The error says why no action
    /// may have it.
    pub fn pressed(k: &KeyLike) -> Result<Combo, String> {
        if k.platform {
            return Err("The Windows key is the system's".into());
        }
        let held = Mods {
            ctrl: k.ctrl,
            alt: k.alt,
            shift: k.shift,
        };
        // A shifted character names the key it is on.
        let digits = "123456789".chars().map(String::from);
        let on = (["plus", "minus", "comma", "period"]
            .map(String::from)
            .into_iter())
        .chain(digits)
        .map(|key| Combo { mods: held, key })
        .find(|c| c.matches(k));
        let combo = on.unwrap_or_else(|| Combo::new(held, &k.key));
        Combo::parse(&combo.to_string())
    }

    /// Key caps, modifiers first.
    pub fn caps(&self) -> Vec<String> {
        let mut caps: Vec<String> = self.mods.names().map(cap).collect();
        caps.push(cap(&self.key));
        caps
    }

    /// As a person reads it: "Ctrl+Shift+U".
    pub fn words(&self) -> String {
        self.caps().join("+")
    }

    /// The names the platforms report its key by. They drop Shift from a
    /// key whose shifted character they report instead (Ctrl+Shift+2 comes
    /// as Ctrl+\" on a Finnish keyboard and Ctrl+@ on a US one), so with
    /// Shift it is also each layout's character there. Where the layouts
    /// clash, on `(` and `)`, the Finnish one wins.
    fn names(&self) -> impl Iterator<Item = &str> {
        let plain = match self.key.as_str() {
            "plus" => "+",
            "minus" => "-",
            "comma" => ",",
            "period" => ".",
            key => key,
        };
        let others: &[&str] = match (self.mods.shift, plain) {
            // The Plus key types = on a US keyboard, + with Shift; on a
            // Finnish one + and ?.
            (false, "+") => &["="],
            (true, "+") => &["=", "?"],
            (true, "-") => &["_"],
            (true, ",") => &[";", "<"],
            (true, ".") => &[":", ">"],
            (true, "1") => &["!"],
            (true, "2") => &["\"", "@"],
            (true, "3") => &["#"],
            (true, "4") => &["¤", "$"],
            (true, "5") => &["%"],
            (true, "6") => &["&", "^"],
            (true, "7") => &["/"],
            (true, "8") => &["(", "*"],
            (true, "9") => &[")"],
            _ => &[],
        };
        std::iter::once(plain).chain(others.iter().copied())
    }

    /// One key could be both.
    pub fn overlaps(&self, other: &Combo) -> bool {
        self.mods == other.mods && self.names().any(|a| other.names().any(|b| a == b))
    }

    /// Its press, as the platform reports it.
    pub fn stroke(&self) -> gpui::Keystroke {
        gpui::Keystroke {
            key: self.names().next().unwrap_or_default().into(),
            modifiers: gpui::Modifiers {
                control: self.mods.ctrl,
                alt: self.mods.alt,
                shift: self.mods.shift,
                ..Default::default()
            },
            key_char: None,
        }
    }

    /// It is the key pressed.
    pub fn matches(&self, k: &KeyLike) -> bool {
        let held = Mods {
            ctrl: k.ctrl,
            alt: k.alt,
            shift: k.shift,
        };
        let letter = |name: &str| name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic();
        !k.platform
            && held == self.mods
            && self.names().any(|name| {
                k.key.eq_ignore_ascii_case(name) || (!letter(name) && k.ch.as_deref() == Some(name))
            })
    }

    /// Why no action may have it, whatever else is mapped: the system or
    /// a text field takes it.
    pub fn reserved(&self) -> Option<&'static str> {
        let Mods { ctrl, alt, shift } = self.mods;
        match (ctrl, alt, shift, self.key.as_str()) {
            (_, true, _, "tab") => Some("switches windows in Windows"),
            (_, true, _, "f4") => Some("closes the window in Windows"),
            (_, true, _, "escape") => Some("switches windows in Windows"),
            (_, true, _, "space") => Some("opens the window's menu in Windows"),
            (true, _, false, "escape") => Some("opens Start in Windows"),
            (true, _, true, "escape") => Some("never reaches an app in Windows"),
            (true, _, true, "0") => Some("never reaches an app in Windows"),
            (_, _, _, "escape") => Some("closes what is open"),
            (true, _, false, "a" | "c" | "v" | "x" | "z" | "y" | "w" | "enter")
            | (true, _, true, "z")
            | (true, _, _, "left" | "right" | "backspace") => Some("edits text in every field"),
            _ => None,
        }
    }

    /// Why the system may not hand it to the app whichever program has the
    /// keyboard: every other program would lose it.
    pub fn not_global(&self) -> Option<&'static str> {
        let Mods { ctrl, alt, shift } = self.mods;
        let key = self.key.as_bytes();
        let plain = matches!(key, [c] if c.is_ascii_alphanumeric()) || function_key(&self.key);
        match shift && ctrl != alt && plain {
            true => None,
            false => Some(
                "would be lost to every other program: this one takes Ctrl+Shift or Alt+Shift \
                 with a letter, digit or function key",
            ),
        }
    }

    /// What a program in a terminal loses when an action has it.
    pub fn costs(&self) -> Option<String> {
        let Mods { ctrl, alt, shift } = self.mods;
        let letter = self.key.len() == 1 && self.key.as_bytes()[0].is_ascii_lowercase();
        (alt || (ctrl && !shift && letter) || self.mods == Mods::default())
            .then(|| format!("Programs in a terminal no longer get {}.", self.words()))
    }
}

/// The virtual key Windows reports for a key as `keys.toml` names it; none
/// for a key each layout has elsewhere.
pub fn virtual_key(key: &str) -> Option<u32> {
    Some(match key {
        "tab" => 0x09,
        "enter" => 0x0d,
        "space" => 0x20,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "end" => 0x23,
        "home" => 0x24,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "insert" => 0x2d,
        "delete" => 0x2e,
        "plus" => 0xbb,
        "comma" => 0xbc,
        "minus" => 0xbd,
        "period" => 0xbe,
        key => match key.as_bytes() {
            [c] if c.is_ascii_alphanumeric() => u32::from(c.to_ascii_uppercase()),
            [b'f', n @ ..] => {
                let n: u32 = std::str::from_utf8(n).ok()?.parse().ok()?;
                (1..=24).contains(&n).then_some(0x6f + n)?
            }
            _ => return None,
        },
    })
}

/// As the file writes it.
impl fmt::Display for Combo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for name in self.mods.names() {
            write!(f, "{name}+")?;
        }
        f.write_str(&self.key)
    }
}

fn canonical(key: &str) -> String {
    match key {
        "+" | "=" => "plus".into(),
        "-" => "minus".into(),
        "," => "comma".into(),
        "." => "period".into(),
        " " => "space".into(),
        key => key.to_lowercase(),
    }
}

fn function_key(key: &str) -> bool {
    (key.strip_prefix('f'))
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n))
}

fn known(key: &str) -> bool {
    const NAMED: [&str; 18] = [
        "plus",
        "minus",
        "comma",
        "period",
        "space",
        "tab",
        "enter",
        "escape",
        "backspace",
        "delete",
        "insert",
        "home",
        "end",
        "pageup",
        "pagedown",
        "left",
        "right",
        "up",
    ];
    let one = key.chars().count() == 1 && key.chars().all(char::is_alphanumeric);
    one || key == "down" || NAMED.contains(&key) || function_key(key)
}

fn cap(key: &str) -> String {
    match key {
        "comma" => ",".into(),
        "period" => ".".into(),
        "pageup" => "Page Up".into(),
        "pagedown" => "Page Down".into(),
        key if key.chars().count() == 1 || function_key(key) => key.to_uppercase(),
        key => {
            let mut chars = key.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        }
    }
}

/// The groups, as the file names them.
pub mod group {
    pub const PANELS: &str = "panels";
    pub const SESSIONS: &str = "sessions";
    pub const TABS: &str = "tabs";
    pub const VIEWS: &str = "views";
    pub const PAGES: &str = "pages";
    pub const FILES: &str = "files";
}

/// Where an action's key works. Two actions clash when one place hears
/// both; a page's own key instead hides an app-wide one while it shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Everywhere,
    Page(&'static str),
}

/// An action as its page declares it.
#[derive(Clone, Debug)]
pub struct Action {
    /// Its name in the file. None: its keys are fixed.
    pub id: Option<Cow<'static, str>>,
    pub label: String,
    pub group: Option<&'static str>,
    pub scope: Scope,
    pub default: Vec<Combo>,
    /// It may not be left without a key: the way back to the others.
    pub needed: bool,
    /// No page's own key may hide it.
    pub solid: bool,
    /// The system hands it over whichever program has the keyboard.
    pub global: bool,
}

/// The user's changes, as `keys.toml` holds them. Its text is kept as
/// written: comments, and entries this version does not know, survive a
/// change made in Settings.
#[derive(Clone, Debug, Default)]
pub struct KeysFile {
    doc: DocumentMut,
}

const GROUPS: &str = "groups";
const ACTIONS: &str = "actions";

impl KeysFile {
    pub fn parse(text: &str) -> Result<Self, String> {
        text.parse()
            .map(|doc| Self { doc })
            .map_err(|e: toml_edit::TomlError| e.to_string())
    }

    pub fn text(&self) -> String {
        self.doc.to_string()
    }

    /// It has an entry for `action` or its group.
    pub fn names(&self, action: &Action) -> bool {
        let has = |table, name: Option<&str>| {
            name.is_some_and(|name| self.entries(table).contains_key(name))
        };
        has(GROUPS, action.group) || has(ACTIONS, action.id.as_deref())
    }

    /// `action` and its group have no entry any more. What this version
    /// does not know stays.
    pub fn forget(&mut self, action: &Action) {
        if let Some(group) = action.group {
            self.set(GROUPS, group, None);
        }
        if let Some(id) = action.id.as_deref() {
            self.set(ACTIONS, id, None);
        }
    }

    fn entries(&self, table: &str) -> BTreeMap<String, Result<String, String>> {
        let Some(found) = self.doc.get(table) else {
            return BTreeMap::new();
        };
        let Some(found) = found.as_table_like() else {
            return BTreeMap::from([(String::new(), Err(format!("{table} is not a table")))]);
        };
        let read = |item: &Item| match item.as_str() {
            Some(text) => Ok(text.to_string()),
            None => {
                Err("it is not keys in quotes (a name with a dot is in quotes too)".to_string())
            }
        };
        found
            .iter()
            .map(|(name, item)| (name.to_string(), read(item)))
            .collect()
    }

    /// Gives `group` these modifiers; None is its default again.
    pub fn set_group(&mut self, group: &str, mods: Option<Mods>) {
        let text = mods.map(|m| m.names().collect::<Vec<_>>().join("+"));
        self.set(GROUPS, group, text);
    }

    /// Gives the action its own key; `Some(None)` is no key, and None is
    /// its group's or default key again.
    pub fn set_action(&mut self, id: &str, key: Option<Option<&Combo>>) {
        let text = key.map(|k| k.map_or_else(String::new, Combo::to_string));
        self.set(ACTIONS, id, text);
    }

    fn set(&mut self, table: &str, name: &str, text: Option<String>) {
        if self.doc.get(table).is_none_or(|t| !t.is_table_like()) {
            if text.is_none() {
                return;
            }
            self.doc.insert(table, Item::Table(Table::new()));
        }
        let Some(entries) = self.doc[table].as_table_like_mut() else {
            return;
        };
        match (text, entries.get_mut(name).and_then(Item::as_value_mut)) {
            // The comment beside the entry stays with it.
            (Some(text), Some(old)) => {
                let decor = old.decor().clone();
                *old = text.into();
                *old.decor_mut() = decor;
            }
            (Some(text), None) => {
                entries.insert(name, value(text));
            }
            (None, None) => {
                entries.remove(name);
            }
            (None, Some(old)) => {
                // The entry goes and the comments around it stay, which the
                // document cannot do: an entry owns the comments above it.
                const GONE: &str = "\u{1}gone";
                let decor = old.decor().clone();
                *old = GONE.into();
                *old.decor_mut() = decor;
                let marked = value(GONE).to_string();
                let text: String = (self.doc.to_string().split_inclusive('\n'))
                    .filter_map(|line| match line.split_once(marked.trim()) {
                        None => Some(line),
                        Some((_, after)) => Some(after.trim_start()).filter(|a| !a.is_empty()),
                    })
                    .collect();
                match text.parse() {
                    Ok(doc) => self.doc = doc,
                    // An inline table's entries share a line.
                    Err(_) => {
                        if let Some(entries) = self.doc[table].as_table_like_mut() {
                            entries.remove(name);
                        }
                    }
                }
            }
        }
    }
}

/// Where an action's key comes from. Of two actions on one key, the first
/// of these keeps it: a group's comes last, since one that cannot follow
/// its group has its default to stay on.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum From {
    /// The app's own, which cannot be changed.
    Fixed,
    Own,
    Default,
    Group,
}

/// An entry of the file that does not do what it says, for a person.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The action or group it is about, as the file names it.
    pub name: String,
    pub text: String,
    /// Where two want one key: what the one left without is called, and the
    /// name of the one that has it, if it can be changed.
    pub loser: Option<String>,
    pub winner: Option<String>,
}

/// The keys that work, for each action in the order given.
#[derive(Clone, Debug, Default)]
pub struct Resolved {
    pub keys: Vec<(From, Vec<Combo>)>,
    /// Why an action does not follow its group; it has its default then.
    pub stays: Vec<Option<String>>,
    pub problems: Vec<Problem>,
}

/// The keys every action has under `file`, and what in it does not work.
pub fn resolve(actions: &[Action], file: &KeysFile) -> Resolved {
    let mut out = Resolved::default();
    let mut problem = |name: &str, text: String| {
        out.problems.push(Problem {
            name: name.into(),
            text,
            loser: None,
            winner: None,
        })
    };

    let known_groups: BTreeSet<_> = actions.iter().filter_map(|a| a.group).collect();
    let mut groups = BTreeMap::new();
    for (name, entry) in file.entries(GROUPS) {
        match entry.and_then(|text| Mods::parse(&text)) {
            Err(why) => problem(&name, why),
            Ok(_) if !known_groups.contains(name.as_str()) => {
                problem(&name, "no group is called that".into())
            }
            Ok(mods) => {
                groups.insert(name, mods);
            }
        }
    }
    let known_ids: BTreeSet<_> = actions.iter().filter_map(|a| a.id.as_deref()).collect();
    let mut own = BTreeMap::new();
    for (name, entry) in file.entries(ACTIONS) {
        let read = entry.and_then(|text| match text.trim() {
            "" => Ok(None),
            text => Combo::parse(text).map(Some),
        });
        match read {
            Err(why) => problem(&name, why),
            Ok(_) if !known_ids.contains(name.as_str()) => {
                problem(&name, "no action is called that".into())
            }
            Ok(key) => {
                own.insert(name, key);
            }
        }
    }

    // What each asks for.
    let mut keys: Vec<(From, Vec<Combo>)> = Vec::with_capacity(actions.len());
    for a in actions {
        let Some(id) = a.id.as_deref() else {
            keys.push((From::Fixed, a.default.clone()));
            continue;
        };
        let asked = match (own.get(id), a.group.and_then(|g| groups.get(g))) {
            (Some(None), _) if a.needed => {
                problem(id, format!("{} needs a key", a.label));
                (From::Default, a.default.clone())
            }
            (Some(key), _) => (From::Own, key.iter().cloned().collect()),
            (None, Some(&mods)) => {
                let with = |k: &Combo| Combo::new(mods, &k.key);
                (From::Group, a.default.iter().map(with).collect())
            }
            (None, None) => (From::Default, a.default.clone()),
        };
        keys.push(asked);
    }

    // One that cannot follow its group stays on its default, which may put
    // another off the key it wanted: settled again until none is.
    out.stays = vec![None; actions.len()];
    let found = loop {
        let (got, found) = settle(actions, &keys);
        let mut moved = false;
        for (i, p) in &found {
            if keys[*i].0 == From::Group {
                keys[*i] = (From::Default, actions[*i].default.clone());
                out.stays[*i] = Some(p.text.clone());
                moved = true;
            }
        }
        if !moved {
            out.keys = got;
            break found;
        }
    };
    let (clashes, reserved): (Vec<_>, Vec<_>) =
        (found.into_iter().map(|(_, p)| p)).partition(|p| p.loser.is_some());
    out.problems.extend(reserved);
    out.problems.extend(clashes);
    out
}

/// An action's keys and where they come from.
type Asked = (From, Vec<Combo>);

/// What each action gets of the keys it asks for, and who is refused one:
/// the way back to every other action first, then in the order of [`From`].
fn settle(actions: &[Action], asked: &[Asked]) -> (Vec<Asked>, Vec<(usize, Problem)>) {
    let mut keys = asked.to_vec();
    let mut refused = vec![];
    let mut order: Vec<usize> = (0..actions.len()).collect();
    order.sort_by_key(|&i| (!actions[i].needed, asked[i].0));
    // The defaults are the app's own choice, made with each other, the
    // system and the fixed keys in mind, however an action comes to its own.
    let changed = |i: usize, key: &Combo| {
        matches!(asked[i].0, From::Own | From::Group) && !actions[i].default.contains(key)
    };
    // A page's own key may hide an app-wide one, and the defaults do so on
    // purpose; a change may not hide what works everywhere alike, nor take
    // a key that is fixed anywhere.
    let clash = |a: (usize, &Combo), b: (usize, &Combo)| {
        let either = changed(a.0, a.1) || changed(b.0, b.1);
        let (one, two) = (&actions[a.0], &actions[b.0]);
        if asked[a.0].0 == From::Fixed || asked[b.0].0 == From::Fixed {
            return either;
        }
        one.scope == two.scope || ((one.solid || two.solid) && either)
    };
    let mut taken: Vec<(usize, Combo)> = vec![];
    for i in order {
        let a = &actions[i];
        let name = a.id.as_deref().unwrap_or(&a.label);
        keys[i].1.retain(|key| {
            let mut problem = Problem {
                name: name.into(),
                text: String::new(),
                loser: None,
                winner: None,
            };
            let not_global = || key.not_global().filter(|_| a.global);
            if let Some(why) = (key.reserved().or_else(not_global)).filter(|_| changed(i, key)) {
                problem.text = format!("{} {why}", key.words());
                refused.push((i, problem));
                return false;
            }
            let other = (taken.iter()).find(|(j, k)| k.overlaps(key) && clash((i, key), (*j, k)));
            if let Some((j, _)) = other {
                problem.text = format!("{} is {}", key.words(), actions[*j].label);
                problem.loser = Some(a.label.clone());
                problem.winner = actions[*j].id.as_deref().map(String::from);
                refused.push((i, problem));
                return false;
            }
            taken.push((i, key.clone()));
            true
        });
        // The way back always has a key.
        if a.needed && keys[i].1.is_empty() {
            keys[i] = (From::Default, a.default.clone());
            taken.extend(a.default.iter().map(|k| (i, k.clone())));
        }
    }
    (keys, refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn action(
        id: &'static str,
        group: Option<&'static str>,
        scope: Scope,
        default: &str,
    ) -> Action {
        Action {
            id: Some(id.into()),
            label: id.into(),
            group,
            scope,
            default: vec![Combo::parse(default).unwrap()],
            needed: id == "app.keys",
            solid: id == "app.keys",
            global: id == "app.report",
        }
    }

    fn actions() -> Vec<Action> {
        use Scope::*;
        let panels = Some("panels");
        vec![
            action("app.keys", None, Everywhere, "ctrl+shift+k"),
            action("plugins.panel", panels, Everywhere, "ctrl+shift+u"),
            action("brain.panel", panels, Everywhere, "ctrl+shift+b"),
            action("files.panel", panels, Everywhere, "ctrl+shift+i"),
            action("files.open", None, Everywhere, "ctrl+shift+o"),
            action("files.symbol", None, Page("files"), "ctrl+shift+o"),
            Action {
                id: None,
                ..action("Save", None, Page("files"), "ctrl+s")
            },
            action("pages.issues", Some("pages"), Everywhere, "ctrl+f4"),
        ]
    }

    /// Each action's keys, and the problems as "name: text".
    fn under(text: &str) -> (BTreeMap<String, String>, Vec<String>) {
        let all = actions();
        let got = resolve(&all, &KeysFile::parse(text).unwrap());
        let words = |keys: &[Combo]| keys.iter().map(Combo::words).collect::<Vec<_>>().join(" ");
        (
            (all.iter().zip(&got.keys))
                .map(|(a, (_, keys))| (a.label.clone(), words(keys)))
                .collect(),
            (got.problems.iter())
                .map(|p| format!("{}: {}", p.name, p.text))
                .collect(),
        )
    }

    /// AH131: no two things on one key where both are heard, and the way
    /// back to the shortcuts always works.
    #[test]
    fn a_change_never_takes_a_fixed_key_nor_hides_the_way_back() {
        let mut all = actions();
        all.push(Action {
            id: None,
            label: "Save".into(),
            group: None,
            scope: Scope::Page("files"),
            default: vec![Combo::parse("ctrl+s").unwrap()],
            needed: false,
            solid: false,
            global: false,
        });
        for (id, key) in [
            ("files.symbol", "ctrl+shift+k"),
            ("plugins.panel", "ctrl+s"),
            ("files.symbol", "ctrl+s"),
        ] {
            let mut file = KeysFile::default();
            file.set_action(id, Some(Some(&Combo::parse(key).unwrap())));
            let got = resolve(&all, &file);
            assert_eq!(got.problems.len(), 1, "{id} on {key}");
            assert_eq!(got.problems[0].name, id);
            assert_eq!(got.keys[0].1, all[0].default, "the way back stays");
        }
        assert!(resolve(&all, &KeysFile::default()).problems.is_empty());
    }

    #[test]
    fn the_defaults_stand_with_an_empty_file() {
        let (keys, problems) = under("");
        assert_eq!(keys["plugins.panel"], "Ctrl+Shift+U");
        // A page's own key hides an app-wide one; it is no clash.
        assert_eq!(keys["files.open"], keys["files.symbol"]);
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn a_group_changes_every_action_without_a_key_of_its_own() {
        let (keys, problems) = under(
            "[groups]\npanels = \"alt\"\n[actions]\n\"brain.panel\" = \"ctrl+shift+g\"\n\"files.panel\" = \"\"\n",
        );
        assert_eq!(keys["plugins.panel"], "Alt+U");
        assert_eq!(keys["brain.panel"], "Ctrl+Shift+G");
        assert_eq!(keys["files.panel"], "", "no key, though its group has one");
        assert_eq!(keys["files.open"], "Ctrl+Shift+O", "another group's");
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn two_actions_swap_keys() {
        let (keys, problems) = under(
            "[actions]\n\"plugins.panel\" = \"ctrl+shift+b\"\n\"brain.panel\" = \"ctrl+shift+u\"\n",
        );
        assert_eq!(keys["plugins.panel"], "Ctrl+Shift+B");
        assert_eq!(keys["brain.panel"], "Ctrl+Shift+U");
        assert!(problems.is_empty(), "{problems:?}");
    }

    #[test]
    fn of_two_on_one_key_the_users_own_keeps_it_and_the_other_has_none() {
        let (keys, problems) = under("[actions]\n\"plugins.panel\" = \"ctrl+shift+b\"\n");
        assert_eq!(keys["plugins.panel"], "Ctrl+Shift+B");
        assert_eq!(keys["brain.panel"], "");
        assert_eq!(problems, ["brain.panel: Ctrl+Shift+B is plugins.panel"]);
    }

    #[test]
    fn a_page_keeps_its_fixed_keys_and_every_shortcut_its_way_back() {
        let (keys, problems) = under(
            "[actions]\n\"files.symbol\" = \"ctrl+s\"\n\"app.keys\" = \"\"\n\"plugins.panel\" = \"ctrl+shift+k\"\n",
        );
        assert_eq!(keys["Save"], "Ctrl+S");
        assert_eq!(keys["files.symbol"], "");
        assert_eq!(keys["app.keys"], "Ctrl+Shift+K");
        assert_eq!(keys["plugins.panel"], "");
        assert_eq!(
            problems,
            [
                "app.keys: app.keys needs a key",
                "plugins.panel: Ctrl+Shift+K is app.keys",
                "files.symbol: Ctrl+S is Save",
            ]
        );
    }

    #[test]
    fn what_windows_and_fields_take_is_refused() {
        let (keys, problems) =
            under("[groups]\npages = \"alt\"\n[actions]\n\"plugins.panel\" = \"ctrl+c\"\n");
        assert_eq!(keys["pages.issues"], "Ctrl+F4", "it stays");
        assert_eq!(keys["plugins.panel"], "");
        assert_eq!(
            problems,
            ["plugins.panel: Ctrl+C edits text in every field"]
        );
    }

    /// One that cannot follow its group stays on its default with the
    /// reason, and follows the group's next change.
    #[test]
    fn who_cannot_follow_its_group_stays_and_says_why() {
        let page = Scope::Page("files");
        let all = [
            action("files.copy", Some("files"), page, "ctrl+shift+c"),
            action("files.folders", Some("files"), page, "ctrl+shift+e"),
            action("files.recent", Some("files"), page, "ctrl+shift+l"),
            Action {
                id: None,
                ..action("Find", None, page, "ctrl+e")
            },
            Action {
                id: None,
                ..action("Copy", None, Scope::Page("sessions"), "ctrl+shift+c")
            },
            action("tabs.1", Some("tabs"), Scope::Everywhere, "ctrl+1"),
            action("views.1", Some("views"), Scope::Everywhere, "ctrl+shift+1"),
        ];
        let under = |text: &str| {
            let got = resolve(&all, &KeysFile::parse(text).unwrap());
            assert!(got.problems.is_empty(), "{text}: {:?}", got.problems);
            let keys: Vec<String> = (got.keys.iter()).map(|(_, k)| k[0].to_string()).collect();
            (keys, got.stays)
        };
        let (keys, stays) = under("groups.files = \"ctrl\"");
        assert_eq!(keys[..3], ["ctrl+shift+c", "ctrl+shift+e", "ctrl+l"]);
        assert_eq!(
            stays[0].as_deref(),
            Some("Ctrl+C edits text in every field")
        );
        assert_eq!(stays[1].as_deref(), Some("Ctrl+E is Find"));
        assert_eq!(stays[2], None);
        let (keys, _) = under("groups.files = \"alt\"");
        assert_eq!(keys[..3], ["alt+c", "alt+e", "alt+l"]);
        // Its own default is never refused it.
        under("actions.\"files.copy\" = \"ctrl+shift+c\"");
        // Views hold their digits until they change too.
        let (keys, stays) = under("groups.tabs = \"ctrl+shift\"");
        assert_eq!(keys[5..], ["ctrl+1", "ctrl+shift+1"]);
        assert_eq!(stays[5].as_deref(), Some("Ctrl+Shift+1 is views.1"));
        let (keys, _) = under("[groups]\ntabs = \"ctrl+shift\"\nviews = \"ctrl\"");
        assert_eq!(keys[5..], ["ctrl+shift+1", "ctrl+1"]);
    }

    /// A key the system hands over is lost to every other program, so it is
    /// one that programs leave alone.
    #[test]
    fn a_global_key_takes_no_common_key_from_other_programs() {
        for (key, may) in [
            ("ctrl+shift+f12", true),
            ("alt+shift+r", true),
            ("ctrl+shift+2", true),
            ("ctrl+s", false),
            ("alt+f", false),
            ("f5", false),
            ("ctrl+shift+plus", false),
            ("ctrl+shift+ö", false),
        ] {
            let all = [action(
                "app.report",
                None,
                Scope::Everywhere,
                "ctrl+shift+f12",
            )];
            let mut file = KeysFile::default();
            file.set_action("app.report", Some(Some(&Combo::parse(key).unwrap())));
            let got = resolve(&all, &file);
            assert_eq!(got.problems.is_empty(), may, "{key}: {:?}", got.problems);
            assert_eq!(got.keys[0].1.len(), usize::from(may), "{key}");
        }
    }

    #[test]
    fn an_entry_that_does_not_read_leaves_the_rest_working() {
        let (keys, problems) = under(
            "[groups]\npanels = \"alt\"\nviews = \"alt\"\n[actions]\n\"plugins.panel\" = \"ctrl+alt+u\"\n\"brain.panel\" = 4\n\"gone\" = \"alt+g\"\n\"files.open\" = \"o\"\n",
        );
        assert_eq!(keys["plugins.panel"], "Alt+U", "its group's");
        assert_eq!(keys["files.open"], "Ctrl+Shift+O");
        assert_eq!(
            problems,
            [
                "views: no group is called that",
                "brain.panel: it is not keys in quotes (a name with a dot is in quotes too)",
                "files.open: O alone is typing",
                "gone: no action is called that",
                "plugins.panel: Ctrl+Alt is AltGr, which types characters",
            ]
        );
    }

    #[test]
    fn a_change_keeps_what_the_user_wrote_around_it() {
        let text = "# mine\n[groups]\npanels = \"alt\" # near the thumb\n\n[actions]\n\"later.version\" = \"alt+l\"\n";
        let mut file = KeysFile::parse(text).unwrap();
        file.set_group("panels", Some(Mods::CTRL_SHIFT));
        file.set_action("brain.panel", Some(Some(&Combo::new(Mods::ALT, "+"))));
        file.set_action("files.panel", Some(None));
        assert_eq!(
            file.text(),
            "# mine\n[groups]\npanels = \"ctrl+shift\" # near the thumb\n\n[actions]\n\"later.version\" = \"alt+l\"\n\"brain.panel\" = \"alt+plus\"\n\"files.panel\" = \"\"\n"
        );
        file.set_group("panels", Some(Mods::ALT));
        file.set_action("brain.panel", None);
        file.set_action("files.panel", None);
        assert_eq!(file.text(), text);
        // An entry goes without the comments around it.
        let mut file = KeysFile::parse(
            "[actions]\n# for the left hand\n\"brain.panel\" = \"alt+b\" # was B\n\"files.panel\" = \"alt+f\"\n",
        )
        .unwrap();
        file.set_action("brain.panel", None);
        file.set_action("files.panel", None);
        assert_eq!(file.text(), "[actions]\n# for the left hand\n# was B\n");
        let mut inline =
            KeysFile::parse("groups = { panels = \"alt\", views = \"alt\" }\n").unwrap();
        inline.set_group("panels", None);
        assert!(inline.text().contains("views") && !inline.text().contains("panels"));
        let mut empty = KeysFile::default();
        empty.set_action("brain.panel", None);
        assert_eq!(empty.text(), "");
    }

    #[test]
    fn keys_read_back_as_they_are_written() {
        for text in [
            "ctrl+shift+u",
            "alt+plus",
            "ctrl+comma",
            "f8",
            "ctrl+shift+f12",
        ] {
            assert_eq!(Combo::parse(text).unwrap().to_string(), text);
        }
        assert_eq!(Combo::parse("Ctrl++").unwrap().to_string(), "ctrl+plus");
        assert_eq!(Combo::parse("alt+=").unwrap().words(), "Alt+Plus");
        for text in [
            "",
            "u",
            "shift+u",
            "ctrl",
            "win+u",
            "ctrl+ctrl+u",
            "ctrl+wat",
        ] {
            assert!(Combo::parse(text).is_err(), "{text}");
        }
    }
}
