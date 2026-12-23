//! Whether the system hands the app its global key (ADR 0008), as Settings
//! says it. The app's binary holds the key; the shell follows what it says.

use crate::keymap::Combo;
use gpui::{App, Global};

/// How the key stands with the system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// The action has no key, or the app asks for none.
    Off,
    /// Shortcuts are off: the key works nowhere, and is given back.
    ShortcutsOff,
    /// The system has not answered yet.
    Asked(Combo),
    Held(Combo),
    /// Another program has it.
    Taken(Combo),
    /// The system refused it for another reason, which the log has.
    Refused(Combo),
    /// This system hands no key over ("Wayland").
    Unavailable(&'static str),
}

impl State {
    /// For a person, beside the key in Settings.
    pub fn words(&self) -> Option<String> {
        Some(match self {
            State::Off | State::Asked(_) => return None,
            State::ShortcutsOff => "Off with shortcuts".into(),
            State::Held(_) => "Works in every program".into(),
            State::Taken(key) => format!(
                "Another program has {}; it works only inside Swarm",
                key.words()
            ),
            State::Refused(key) => format!(
                "The system did not give Swarm {}; it works only inside Swarm",
                key.words()
            ),
            State::Unavailable(system) => format!("Works only inside Swarm on {system}"),
        })
    }
}

struct Now(State);

impl Global for Now {}

/// How the key stands; Off in an app that asks for none.
pub fn state(cx: &App) -> State {
    cx.try_global::<Now>().map_or(State::Off, |s| s.0.clone())
}

pub fn set_state(state: State, cx: &mut App) {
    cx.set_global(Now(state));
    cx.refresh_windows();
}
