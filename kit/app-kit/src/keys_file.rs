//! `keys.toml` as the app holds it: read at the start and whenever it
//! changes on disk, resolved over every action the pages declare
//! ([`crate::keymap`]), and written when Settings changes it. One per app,
//! found by [`keys`]; an app that installs none has the defaults.

use crate::chords::Chord;
use crate::keymap::{self, Action, Combo, From, KeysFile, Mods, Problem, Resolved, Scope};
use crate::settings_file;
use ahjo_core::Error;
use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, Task};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub struct Keys {
    path: Option<PathBuf>,
    file: KeysFile,
    /// The text last read or written, by which the app's own write is
    /// told from an edit.
    known: String,
    /// Why the file does not read: the keys stay as they were, and it is
    /// not written over.
    unread: Option<String>,
    actions: Vec<Action>,
    now: HashMap<Cow<'static, str>, (From, Vec<Combo>)>,
    /// Why an action does not follow its group, by its name.
    stays: HashMap<Cow<'static, str>, String>,
    problems: Vec<Problem>,
    _watch: Option<(notify::RecommendedWatcher, Task<()>)>,
}

/// Something about the file the user should hear.
pub struct Trouble(pub Error);

impl EventEmitter<Trouble> for Keys {}

struct Installed(Entity<Keys>);

impl Global for Installed {}

/// The app's keys, once installed.
pub fn keys(cx: &App) -> Option<Entity<Keys>> {
    cx.try_global::<Installed>().map(|k| k.0.clone())
}

/// The first key that runs action `id`; none when it has none.
pub fn first(id: &str, cx: &App) -> Option<Combo> {
    keys(cx)?.read(cx).of(id).first().cloned()
}

/// The keys of action `id` as a hint writes them ("Ctrl+Shift+U"); none
/// when it has none.
pub fn hint(id: &str, cx: &App) -> Option<String> {
    first(id, cx).map(|key| key.words())
}

/// `words` with action `id`'s keys after them, for a tooltip; the words
/// alone when it has none.
pub fn with_hint(words: &str, id: &str, cx: &App) -> String {
    match hint(id, cx) {
        Some(keys) => format!("{words}  {keys}"),
        None => words.into(),
    }
}

/// Reads `path` for `actions`, and holds and watches it for the app.
pub fn install(path: Option<PathBuf>, actions: Vec<Action>, cx: &mut App) -> Entity<Keys> {
    let keys = cx.new(|cx| {
        let mut keys = Keys {
            path,
            file: KeysFile::default(),
            known: String::new(),
            unread: None,
            actions,
            now: HashMap::new(),
            stays: HashMap::new(),
            problems: vec![],
            _watch: None,
        };
        keys.read();
        keys.watch(cx);
        keys
    });
    cx.set_global(Installed(keys.clone()));
    keys
}

/// The actions `chords` declare on `page`; none for the app's own.
pub fn actions(page: Option<&'static str>, chords: &[Chord]) -> Vec<Action> {
    chords
        .iter()
        .filter(|c| !c.keys.is_empty())
        .map(|c| Action {
            id: c.id.clone(),
            label: c.name.clone().unwrap_or_else(|| c.label.clone()),
            group: c.group,
            scope: match page {
                Some(page) if !c.everywhere => Scope::Page(page),
                _ => Scope::Everywhere,
            },
            default: c.keys.clone(),
            needed: c.keys_off,
            solid: c.everywhere_alike(page.is_none()),
            global: c.global,
        })
        .collect()
}

/// The keys `page` takes itself, which no shortcut can have.
pub fn fixed(page: &'static str, keys: &[(&'static str, &'static str)]) -> Vec<Action> {
    keys.iter()
        .map(|&(key, label)| Action {
            id: None,
            label: label.into(),
            group: None,
            scope: Scope::Page(page),
            default: vec![Combo::parse(key).expect("a page's fixed key reads")],
            needed: false,
            solid: false,
            global: false,
        })
        .collect()
}

impl Keys {
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn actions(&self) -> &[Action] {
        &self.actions
    }

    pub fn file(&self) -> &KeysFile {
        &self.file
    }

    /// Every entry of the file that does not do what it says.
    pub fn problems(&self) -> &[Problem] {
        &self.problems
    }

    /// Why the whole file does not read.
    pub fn unread(&self) -> Option<&str> {
        self.unread.as_deref()
    }

    /// The keys that run action `id` now.
    pub fn of(&self, id: &str) -> &[Combo] {
        self.now.get(id).map_or(&[], |(_, keys)| keys)
    }

    /// Where action `id`'s keys come from.
    pub fn from(&self, id: &str) -> From {
        self.now.get(id).map_or(From::Default, |(from, _)| *from)
    }

    /// Gives each of these chords the keys it has now.
    pub fn apply(&self, chords: &mut [Chord]) {
        for c in chords {
            if let Some((_, keys)) = c.id.as_ref().and_then(|id| self.now.get(id)) {
                c.keys.clone_from(keys);
            }
        }
    }

    /// What `change` would do, without doing it: the problems it adds.
    pub fn preview(&self, change: impl FnOnce(&mut KeysFile)) -> Vec<Problem> {
        let mut file = self.file.clone();
        change(&mut file);
        let mut new = keymap::resolve(&self.actions, &file).problems;
        new.retain(|p| !self.problems.contains(p));
        new
    }

    /// Why action `id` would not get `key`.
    pub fn refuses(&self, id: &str, key: &Combo) -> Vec<String> {
        let mut file = self.file.clone();
        file.set_action(id, Some(Some(key)));
        let got = keymap::resolve(&self.actions, &file);
        // Another that would leave its group for it has the key now.
        let put_off = (self.actions.iter().zip(&got.stays))
            .filter(|(_, stays)| stays.is_some())
            .filter_map(|(a, _)| Some((a.id.as_deref()?, a)))
            .filter(|(other, _)| *other != id && self.stays(other).is_none())
            .filter(|(other, _)| self.of(other).iter().any(|k| k.overlaps(key)))
            .map(|(_, a)| format!("{} is {}", key.words(), a.label));
        // A problem it has already counts when it is this action's.
        (got.problems.iter())
            .filter(|p| p.name == id || !self.problems.contains(p))
            .map(|p| match p.loser.as_ref().filter(|_| p.name != id) {
                Some(other) => format!("{} is {other}", key.words()),
                None => p.text.clone(),
            })
            .chain(put_off)
            .collect()
    }

    /// What the file holds for `group` on `mods`: nothing for its default.
    pub fn group_entry(&self, group: &str, mods: Mods) -> Option<Mods> {
        let first = (self.actions.iter()).find(|a| a.group == Some(group) && a.id.is_some());
        let default = first.and_then(|a| a.default.first()).map(|k| k.mods);
        (default != Some(mods)).then_some(mods)
    }

    /// Why action `id` does not follow its group, if it does not.
    pub fn stays(&self, id: &str) -> Option<&str> {
        self.stays.get(id).map(String::as_str)
    }

    /// What each action would have after `change`, in their order.
    pub fn under(&self, change: impl FnOnce(&mut KeysFile)) -> Resolved {
        let mut file = self.file.clone();
        change(&mut file);
        keymap::resolve(&self.actions, &file)
    }

    /// The file changes something.
    pub fn changed(&self) -> bool {
        (self.actions.iter()).any(|a| self.file.names(a))
    }

    /// Every action has its default keys again.
    pub fn restore_all(&mut self, cx: &mut Context<Self>) {
        let actions = self.actions.clone();
        self.change(|file| actions.iter().for_each(|a| file.forget(a)), cx);
    }

    /// `Some(None)` leaves the action without a key; None gives it its
    /// group's or default key again.
    pub fn set_action(&mut self, id: &str, key: Option<Option<&Combo>>, cx: &mut Context<Self>) {
        self.change(|file| file.set_action(id, key), cx);
    }

    /// Changes the file and what works by it, and writes it.
    pub fn change(&mut self, change: impl FnOnce(&mut KeysFile), cx: &mut Context<Self>) {
        // An edit it has not heard of yet, or cannot hear of, is kept.
        self.read();
        if let Some(why) = &self.unread {
            let text = format!("keys.toml was not changed, since it does not read: {why}");
            cx.emit(Trouble(Error::new("settings_unreadable", text)));
            return;
        }
        change(&mut self.file);
        self.resolve();
        cx.notify();
        self.known = self.file.text();
        let (Some(path), text) = (self.path.clone(), self.known.clone()) else {
            return;
        };
        let written = settings_file::write(&path, &text);
        if let Err(why) = written {
            let text = format!("{} could not be saved: {why}", path.display());
            cx.emit(Trouble(Error::new("settings_unwritable", text)));
        }
    }

    fn resolve(&mut self) {
        let got = keymap::resolve(&self.actions, &self.file);
        self.now = (self.actions.iter().zip(got.keys))
            .filter_map(|(a, keys)| Some((a.id.clone()?, keys)))
            .collect();
        self.stays = (self.actions.iter().zip(got.stays))
            .filter_map(|(a, why)| Some((a.id.clone()?, why?)))
            .collect();
        self.problems = got.problems;
    }

    /// Reads the file; no file is the defaults. True when it says
    /// something new.
    fn read(&mut self) -> bool {
        let text = match self.path.as_deref().map(std::fs::read_to_string) {
            None => String::new(),
            Some(Ok(text)) => text,
            Some(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Some(Err(e)) => return self.does_not_read(e.to_string()),
        };
        match KeysFile::parse(&text) {
            Err(why) => self.does_not_read(why),
            Ok(file) => {
                let new = self.unread.take().is_some() || text != self.known || self.now.is_empty();
                if new {
                    self.known = text;
                    self.file = file;
                    self.resolve();
                }
                new
            }
        }
    }

    fn does_not_read(&mut self, why: String) -> bool {
        if self.now.is_empty() {
            self.resolve();
        }
        let new = self.unread.as_deref() != Some(&why);
        self.unread = Some(why);
        new
    }

    /// What to say about the file as it stands, in a line.
    pub fn trouble(&self) -> Option<Error> {
        let text = match (&self.unread, self.problems.as_slice()) {
            (Some(why), _) => format!("keys.toml does not read, so the shortcuts stay: {why}"),
            (None, []) => return None,
            (None, [one]) => format!("keys.toml, {}: {}", one.name, one.text),
            (None, [first, rest @ ..]) => format!(
                "keys.toml, {}: {}, and {} more in Settings",
                first.name,
                first.text,
                rest.len()
            ),
        };
        Some(Error::new("keys", text))
    }

    fn watch(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        let (watcher, changed) = match settings_file::watcher(&path) {
            Ok(watching) => watching,
            Err(why) => {
                // Said once the app listens.
                cx.defer(move |cx| {
                    let text = format!(
                        "{} is not watched ({why}); edits to it apply at the next start",
                        path.display()
                    );
                    if let Some(keys) = keys(cx) {
                        let error = Error::new("settings_unwatched", text);
                        keys.update(cx, |_, cx| cx.emit(Trouble(error)));
                    }
                });
                return;
            }
        };
        let task = cx.spawn(async move |this, cx| {
            while changed.recv().await.is_ok() {
                let read = this.update(cx, |keys, cx| {
                    if keys.read() {
                        if let Some(trouble) = keys.trouble() {
                            cx.emit(Trouble(trouble));
                        }
                        cx.notify();
                    }
                });
                if read.is_err() {
                    break;
                }
            }
        });
        self._watch = Some((watcher, task));
    }
}
