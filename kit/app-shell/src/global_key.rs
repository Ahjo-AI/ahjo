//! Keeps the system's global key on the one the user gave its action
//! (`keys.toml`), says when another program has it, and runs the action
//! when it is pressed. How a system holds a key is the app binary's
//! ([`Holder`]).

use crate::Shell;
use ahjo_app_kit::Hub;
use ahjo_app_kit::chords::KeyLike;
use ahjo_app_kit::frame::{Status, Surface};
use ahjo_app_kit::global_key::{self, State};
use ahjo_app_kit::keymap::Combo;
use ahjo_app_kit::keys_file;
use gpui::{App, AppContext, Context, Entity, Global, WeakEntity, Window};
use std::time::SystemTime;

/// Asks the system to hold a key instead of the last one, or none.
pub type Hold = Box<dyn Fn(Option<Combo>)>;

/// The system's side of one global key.
pub struct Holder {
    /// Holds this key instead of the last one; None gives it back.
    pub hold: Hold,
    pub said: async_channel::Receiver<Said>,
}

/// What the system answers, each about the key it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Held(Combo),
    /// Another program has it.
    Taken(Combo),
    /// It was not given for another reason, which the holder logs.
    Refused(Combo),
    Pressed(Combo),
}

/// The key as the shell follows it.
struct Followed {
    hub: Entity<Hub>,
    id: &'static str,
    /// The action's chord, by its label.
    label: &'static str,
    /// The system's side, or the name of a system that hands no key over.
    hold: Result<Hold, &'static str>,
    /// What the system was last asked to hold.
    asked: Option<Combo>,
    /// The key the status line said is taken, and when it did: it says so
    /// once, and takes it back when it is so no longer.
    told: Option<(Combo, SystemTime)>,
}

impl Followed {
    /// Asks for the key the user's settings give now. One the system did
    /// not give is asked for `again`: nothing tells when it is let go.
    fn sync(&mut self, again: bool, cx: &mut App) {
        let on = self.hub.read(cx).settings.keys;
        let key = keys_file::first(self.id, cx);
        let now = global_key::state(cx);
        let hold = match &self.hold {
            Ok(hold) => hold,
            Err(system) => {
                let system = *system;
                return become_state(
                    match (on, key) {
                        (_, None) => State::Off,
                        (false, _) => State::ShortcutsOff,
                        (true, _) => State::Unavailable(system),
                    },
                    cx,
                );
            }
        };
        let want = key.clone().filter(|_| on);
        let refused = matches!(now, State::Taken(_) | State::Refused(_));
        let changed = self.asked != want;
        if changed || (again && refused) {
            hold(want.clone());
            self.asked = want.clone();
        }
        if changed {
            self.withdraw(cx);
        }
        match want {
            // Asked again, it is refused until the system says otherwise.
            Some(want) if changed => become_state(State::Asked(want), cx),
            Some(_) => {}
            None if key.is_some() => become_state(State::ShortcutsOff, cx),
            None => become_state(State::Off, cx),
        }
    }

    fn withdraw(&mut self, cx: &mut App) {
        if let Some((_, at)) = self.told.take() {
            self.hub.update(cx, |h, cx| h.withdraw(at, cx));
        }
    }

    fn tell(&mut self, key: &Combo, cx: &mut App) {
        if self.told.as_ref().is_some_and(|(told, _)| told == key) {
            return;
        }
        let status = Status::failure(format!(
            "{} is held by another program, so it works only inside Swarm",
            key.words()
        ));
        self.told = Some((key.clone(), status.at));
        self.hub.update(cx, |h, cx| h.report(status, cx));
    }
}

fn become_state(state: State, cx: &mut App) {
    if global_key::state(cx) != state {
        global_key::set_state(state, cx);
    }
}

struct TheKey(WeakEntity<Followed>);

impl Global for TheKey {}

/// Asks again for a key the system did not give, as when the user opens
/// Settings to see how it stands.
pub(crate) fn ask_again(cx: &mut App) {
    cx.defer(|cx| {
        if let Some(key) = cx.try_global::<TheKey>().and_then(|k| k.0.upgrade()) {
            key.update(cx, |k, cx| k.sync(true, cx));
        }
    });
}

impl Shell {
    /// Follows the global key of the action `id`, whose chord is `label`.
    /// `holder` is the system's side, or the name of a system that hands no
    /// key over.
    pub fn follow_global_key(
        &mut self,
        id: &'static str,
        label: &'static str,
        holder: Result<Holder, &'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let hub = self.hub().clone();
        let (hold, said) = match holder {
            Ok(Holder { hold, said }) => (Ok(hold), Some(said)),
            Err(system) => (Err(system), None),
        };
        let key = cx.new(|_| Followed {
            hub: hub.clone(),
            id,
            label,
            hold,
            asked: None,
            told: None,
        });
        cx.set_global(TheKey(key.downgrade()));
        key.update(cx, |k, cx| k.sync(false, cx));
        let follows = key.clone();
        self.keep(cx.observe(&hub, move |_, _, cx| {
            follows.update(cx, |k, cx| k.sync(false, cx));
        }));
        if let Some(keys) = keys_file::keys(cx) {
            let follows = key.clone();
            self.keep(cx.observe(&keys, move |_, _, cx| {
                follows.update(cx, |k, cx| k.sync(false, cx));
            }));
        }
        self.keep(cx.observe_window_activation(window, |_, window, cx| {
            if window.is_window_active() {
                ask_again(cx);
            }
        }));
        let Some(said) = said else { return };
        cx.spawn_in(window, async move |shell, cx| {
            while let Ok(said) = said.recv().await {
                let heard = shell.update_in(cx, |shell, window, cx| {
                    shell.global_key_said(&key, said, window, cx);
                });
                if heard.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn global_key_said(
        &mut self,
        key: &Entity<Followed>,
        said: Said,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // An answer about a key the user has changed since says nothing.
        let asked = key.read(cx).asked.clone();
        let about = |combo: &Combo| asked.as_ref() == Some(combo);
        match said {
            Said::Held(combo) if about(&combo) => {
                key.update(cx, |k, cx| k.withdraw(cx));
                become_state(State::Held(combo), cx);
            }
            Said::Taken(combo) if about(&combo) => {
                key.update(cx, |k, cx| k.tell(&combo, cx));
                become_state(State::Taken(combo), cx);
            }
            Said::Refused(combo) if about(&combo) => {
                key.update(cx, |k, cx| k.withdraw(cx));
                become_state(State::Refused(combo), cx);
            }
            Said::Pressed(combo) if about(&combo) => {
                // The system takes the key before a popup that asks for new
                // keys could hear it.
                let frame = self.hub().read(cx).frame.clone();
                let top = frame.read(cx).stack.top().cloned();
                if window.is_window_active()
                    && let Some(Surface::Popup(open)) = top
                    && let Some(take) = open.popup.keys()
                {
                    let pressed = KeyLike::of_stroke(&combo.stroke());
                    window.defer(cx, move |window, cx| take(&pressed, window, cx));
                    return;
                }
                let label = key.read(cx).label;
                self.run_chord(label, window, cx);
            }
            _ => {}
        }
    }
}
