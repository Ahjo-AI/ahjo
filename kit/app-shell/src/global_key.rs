//! Keeps the system's global key on the one the user gave its action
//! (`keys.toml`), says when another program has it, and runs the action
//! when it is pressed. How a system holds a key is the app binary's
//! ([`Holder`]).

use crate::Shell;
use ahjo_app_kit::chords::KeyLike;
use ahjo_app_kit::frame::{Status, Surface};
use ahjo_app_kit::global_key::{self, State};
use ahjo_app_kit::keymap::Combo;
use ahjo_app_kit::keys_file;
use gpui::{AppContext, Context, Window};

/// The system's side of one global key.
pub struct Holder {
    /// Holds this key instead of the last one; None gives it back.
    pub hold: Box<dyn Fn(Option<Combo>)>,
    pub said: async_channel::Receiver<Said>,
}

/// What the system answers, each about the key it names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Said {
    Held(Combo),
    Taken(Combo),
    Pressed(Combo),
}

/// The key as the shell follows it.
struct Followed {
    id: &'static str,
    /// The action's chord, by its label.
    label: &'static str,
    hold: Box<dyn Fn(Option<Combo>)>,
    /// The key the status line said is taken, so it says so once.
    told: Option<Combo>,
}

impl Followed {
    /// Asks for the key the user's settings give now. One another program
    /// has is asked for again: nothing tells when it is let go.
    fn sync(&self, on: bool, again: bool, cx: &mut gpui::App) {
        let want = keys_file::first(self.id, cx).filter(|_| on);
        let now = global_key::state(cx);
        let asked = match &now {
            State::Asked(key) | State::Held(key) => Some(key),
            State::Taken(key) if !again => Some(key),
            _ => None,
        };
        if asked == want.as_ref() && !(want.is_none() && now != State::Off) {
            return;
        }
        (self.hold)(want.clone());
        // Asked again, it is still taken until the system says otherwise.
        if !matches!((&now, &want), (State::Taken(old), Some(new)) if old == new) {
            global_key::set_state(want.map_or(State::Off, State::Asked), cx);
        }
    }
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
        let Holder { hold, said } = match holder {
            Ok(holder) => holder,
            Err(system) => return global_key::set_state(State::Unavailable(system), cx),
        };
        let key = cx.new(|_| Followed {
            id,
            label,
            hold,
            told: None,
        });
        let hub = self.hub().clone();
        let sync = {
            let (key, hub) = (key.clone(), hub.clone());
            move |again: bool, cx: &mut gpui::App| {
                let on = hub.read(cx).settings.keys;
                key.update(cx, |k, cx| k.sync(on, again, cx));
            }
        };
        sync(false, cx);
        let changed = sync.clone();
        self.keep(cx.observe(&hub, move |_, _, cx| changed(false, cx)));
        if let Some(keys) = keys_file::keys(cx) {
            let changed = sync.clone();
            self.keep(cx.observe(&keys, move |_, _, cx| changed(false, cx)));
        }
        self.keep(cx.observe_window_activation(window, move |_, window, cx| {
            if window.is_window_active() {
                sync(true, cx);
            }
        }));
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
        key: &gpui::Entity<Followed>,
        said: Said,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // An answer about a key the user has changed since says nothing.
        let now = global_key::state(cx);
        let about = |combo: &Combo| matches!(&now, State::Asked(k) | State::Held(k) | State::Taken(k) if k == combo);
        match said {
            Said::Held(combo) if about(&combo) => {
                key.update(cx, |k, _| k.told = None);
                global_key::set_state(State::Held(combo), cx);
            }
            Said::Taken(combo) if about(&combo) => {
                let told = key.update(cx, |k, _| k.told.replace(combo.clone()));
                if told.as_ref() != Some(&combo) {
                    let words = format!(
                        "{} is held by another program, so it works only inside Swarm",
                        combo.words()
                    );
                    self.hub()
                        .clone()
                        .update(cx, |h, cx| h.report(Status::failure(words), cx));
                }
                global_key::set_state(State::Taken(combo), cx);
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
