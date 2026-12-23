//! The system's side of Swarm's one global key (ADR 0008), which opens a
//! report whichever program has the keyboard. The shell says which key
//! ([`ahjo_app_shell::global_key`]); inside Swarm's window the same key is
//! the report's chord, whatever the system answers here.

use ahjo_app_shell::global_key::Holder;

/// Holds the key; the name of a system that hands none over as the error.
pub fn holder() -> Result<Holder, &'static str> {
    #[cfg(windows)]
    return win32::holder();
    #[cfg(not(windows))]
    // Swarm runs under Wayland through its X server, which hears a key only
    // while an X program has the keyboard.
    match std::env::var_os("WAYLAND_DISPLAY") {
        Some(_) => Err("Wayland"),
        None => Err("this system"),
    }
}

/// Windows hands the key to a thread of its own, which holds it until
/// another is asked for or the app ends.
#[cfg(windows)]
mod win32 {
    use super::Holder;
    use ahjo_app_kit::keymap::{Combo, virtual_key};
    use ahjo_app_shell::global_key::Said;
    use windows::Win32::Foundation::{
        ERROR_HOTKEY_ALREADY_REGISTERED, ERROR_INVALID_PARAMETER, LPARAM,
    };
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        HOT_KEY_MODIFIERS, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT, MOD_SHIFT, RegisterHotKey,
        UnregisterHotKey,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetMessageW, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, WM_APP, WM_HOTKEY,
    };

    /// The key's number among the thread's own.
    const KEY: i32 = 1;

    pub fn holder() -> Result<Holder, &'static str> {
        let (say, said) = async_channel::unbounded();
        let (ask, asked) = async_channel::unbounded::<Option<Combo>>();
        let failed = say.clone();
        let (ready, thread) = async_channel::bounded(1);
        let started = std::thread::Builder::new()
            .name("global-key".into())
            .spawn(move || {
                let mut msg = MSG::default();
                // SAFETY: plain Win32 calls. The key is registered to this
                // thread, whose message queue is read here until the app
                // ends; the first call makes that queue, so that a message
                // posted once `ready` is told is not lost.
                unsafe {
                    let _ = PeekMessageW(&mut msg, None, 0, 0, PM_NOREMOVE);
                    let _ = ready.send_blocking(GetCurrentThreadId());
                    let mut held: Option<Combo> = None;
                    while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                        if msg.message == WM_HOTKEY {
                            // One pressed before the key changed is no
                            // press of the key held now.
                            let Some(key) = held.clone().filter(|k| is_press_of(msg.lParam, k))
                            else {
                                continue;
                            };
                            if say.send_blocking(Said::Pressed(key)).is_err() {
                                return;
                            }
                        }
                        // Of several asked for since, the last counts.
                        let Some(want) = std::iter::from_fn(|| asked.try_recv().ok()).last() else {
                            continue;
                        };
                        if held.take().is_some() {
                            let _ = UnregisterHotKey(None, KEY);
                        }
                        let Some(key) = want else { continue };
                        let answer = match register(&key) {
                            Ok(()) => {
                                held = Some(key.clone());
                                Said::Held(key)
                            }
                            Err(why) => {
                                log::warn!("{} was not taken: {why}", key.words());
                                match why.code() == ERROR_HOTKEY_ALREADY_REGISTERED.to_hresult() {
                                    true => Said::Taken(key),
                                    false => Said::Refused(key),
                                }
                            }
                        };
                        if say.send_blocking(answer).is_err() {
                            return;
                        }
                    }
                }
            });
        let thread = started
            .map_err(|e| e.to_string())
            .and_then(|_| thread.recv_blocking().map_err(|e| e.to_string()))
            .map_err(|e| {
                log::error!("the global key is not listened for: {e}");
                "this system"
            })?;
        Ok(Holder {
            hold: Box::new(move |key| {
                let _ = ask.try_send(key.clone());
                // SAFETY: a message without data, to the thread above.
                if let Err(e) = unsafe {
                    PostThreadMessageW(thread, WM_APP, Default::default(), Default::default())
                } {
                    log::error!("the global key was not changed: {e}");
                    if let Some(key) = key {
                        let _ = failed.try_send(Said::Refused(key));
                    }
                }
            }),
            said,
        })
    }

    /// The key as Windows names it: its modifiers and its code.
    fn named(key: &Combo) -> Option<(HOT_KEY_MODIFIERS, u32)> {
        let mut mods = HOT_KEY_MODIFIERS::default();
        for (held, bit) in [
            (key.mods.ctrl, MOD_CONTROL),
            (key.mods.alt, MOD_ALT),
            (key.mods.shift, MOD_SHIFT),
        ] {
            if held {
                mods |= bit;
            }
        }
        Some((mods, virtual_key(&key.key)?))
    }

    /// Whether a hotkey message with this parameter, the modifiers in its
    /// low word and the code in its high, says `key` was pressed.
    fn is_press_of(param: LPARAM, key: &Combo) -> bool {
        let param = param.0 as u32;
        named(key).is_some_and(|(mods, code)| (param & 0xffff, param >> 16) == (mods.0, code))
    }

    fn register(key: &Combo) -> windows::core::Result<()> {
        let (mods, code) =
            named(key).ok_or_else(|| windows::core::Error::from(ERROR_INVALID_PARAMETER))?;
        // SAFETY: registers to this thread, no pointers.
        unsafe { RegisterHotKey(None, KEY, mods | MOD_NOREPEAT, code) }
    }
}
