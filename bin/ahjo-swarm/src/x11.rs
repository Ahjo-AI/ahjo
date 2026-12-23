//! What Swarm asks of an X server beside its window: the global key and the
//! monitor under the pointer. Each caller has a connection of its own, since
//! gpui keeps its own to itself.

use ahjo_app_kit::keymap::{Combo, Mods};
use ahjo_app_shell::global_key::{Holder, Said};
use std::sync::Arc;
use x11rb::connection::Connection;
use x11rb::errors::{ReplyError, ReplyOrIdError};
use x11rb::protocol::xproto::{
    Allow, AtomEnum, ClientMessageEvent, ConnectionExt, CreateWindowAux, EventMask, Grab, GrabMode,
    KeyButMask, KeyPressEvent, Keycode, ModMask, Window, WindowClass,
};
use x11rb::protocol::{ErrorKind, Event};
use x11rb::rust_connection::RustConnection;

/// Alt, and the lock keys a user may have on without meaning them.
const ALT: u32 = 0xffe9;
const NUM_LOCK: u32 = 0xff7f;

/// A connection to the X server and its screen. A Wayland session's own X
/// server is refused: it shows X programs only, to the eye and to a grab.
pub fn connect() -> Result<(RustConnection, usize), &'static str> {
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()) {
        return Err("Wayland");
    }
    let refused = |e: &dyn std::fmt::Display| {
        log::error!("the X server does not answer: {e}");
        "this system"
    };
    let (conn, screen) = x11rb::connect(None).map_err(|e| refused(&e))?;
    let nested = conn
        .query_extension(b"XWAYLAND")
        .map_err(|e| refused(&e))?
        .reply()
        .map_err(|e| refused(&e))?;
    if nested.present {
        return Err("Wayland");
    }
    Ok((conn, screen))
}

/// Holds the key by a grab, on a thread that reads what the server says.
pub fn holder() -> Result<Holder, &'static str> {
    let (conn, screen) = connect()?;
    let refused = |e: &dyn std::fmt::Display| {
        log::error!("the global key is not listened for: {e}");
        "this system"
    };
    let conn = Arc::new(conn);
    let root = conn.setup().roots[screen].root;
    let mailbox = mailbox(&conn, root).map_err(|e| refused(&e))?;
    let (say, said) = async_channel::unbounded();
    let (ask, asked) = async_channel::unbounded::<Option<Combo>>();
    let failed = say.clone();
    let mut grabs = Grabs {
        conn: conn.clone(),
        root,
        key: None,
        codes: Vec::new(),
        mods: Vec::new(),
        is_down: false,
    };
    std::thread::Builder::new()
        .name("global-key".into())
        .spawn(move || {
            let ended = grabs.listen(&asked, &say);
            // A key nobody answers for would leave the user without a
            // keyboard at its next press.
            if let Err(e) = grabs.give_back() {
                log::error!("the X server took the global key back itself: {e}");
            }
            if let Err(e) = ended {
                log::error!("the global key is no longer listened for: {e}");
                if let Some(key) = grabs.key {
                    let _ = say.send_blocking(Said::Refused(key));
                }
            }
        })
        .map_err(|e| refused(&e))?;
    Ok(Holder {
        hold: Box::new(move |key| {
            let is_heard = ask.try_send(key.clone()).is_ok();
            // Any event wakes the thread, which waits for the server only.
            let wake = ClientMessageEvent::new(32, mailbox, AtomEnum::NOTICE, [0u32; 5]);
            let sent = conn
                .send_event(false, mailbox, EventMask::NO_EVENT, wake)
                .map(drop)
                .and_then(|()| conn.flush());
            if let Err(e) = &sent {
                log::error!("the global key was not changed: {e}");
            }
            if let Some(key) = key.filter(|_| !is_heard || sent.is_err()) {
                let _ = failed.try_send(Said::Refused(key));
            }
        }),
        said,
    })
}

/// A window that never shows, to send this connection's thread events.
fn mailbox(conn: &RustConnection, root: Window) -> Result<Window, ReplyOrIdError> {
    let id = conn.generate_id()?;
    conn.create_window(
        0,
        id,
        root,
        0,
        0,
        1,
        1,
        0,
        WindowClass::INPUT_ONLY,
        0,
        &CreateWindowAux::new(),
    )?
    .check()?;
    Ok(id)
}

/// The key held, as the server has it.
struct Grabs {
    conn: Arc<RustConnection>,
    root: Window,
    key: Option<Combo>,
    /// What is grabbed for it: a key may be on more than one place of the
    /// keyboard, and counts whatever lock is on.
    codes: Vec<Keycode>,
    mods: Vec<ModMask>,
    /// The key is down: what the server says of it now is its repeat.
    is_down: bool,
}

impl Grabs {
    fn listen(
        &mut self,
        asked: &async_channel::Receiver<Option<Combo>>,
        say: &async_channel::Sender<Said>,
    ) -> Result<(), ReplyError> {
        loop {
            let said = match self.conn.wait_for_event()? {
                // Of several asked for since, the last counts.
                Event::ClientMessage(_) => {
                    match std::iter::from_fn(|| asked.try_recv().ok()).last() {
                        Some(want) => self.hold(want)?,
                        None => None,
                    }
                }
                // Another layout has the key elsewhere.
                Event::MappingNotify(_) => self.hold(self.key.clone())?,
                Event::KeyPress(e) => self.pressed(&e)?,
                Event::KeyRelease(e) if self.codes.contains(&e.detail) => {
                    let down = self.conn.query_keymap()?.reply()?.keys;
                    self.is_down = down[usize::from(e.detail / 8)] >> (e.detail % 8) & 1 == 1;
                    None
                }
                _ => None,
            };
            if said.is_some_and(|said| say.send_blocking(said).is_err()) {
                return Ok(());
            }
        }
    }

    /// The server waits with the keyboard until it is told whose the press
    /// is. In a window of this app's it is an ordinary key, for the chord or
    /// for a popup that asks for keys.
    fn pressed(&mut self, e: &KeyPressEvent) -> Result<Option<Said>, ReplyError> {
        let is_ours = self.focus_is_ours();
        let whose = match is_ours {
            true => Allow::REPLAY_KEYBOARD,
            false => Allow::ASYNC_KEYBOARD,
        };
        self.conn.allow_events(whose, e.time)?;
        self.conn.flush()?;
        // One pressed before the key changed is no press of this one.
        let mods = ModMask::from(u16::from(e.state) & 0xff);
        let is_key = self.codes.contains(&e.detail) && self.mods.contains(&mods);
        let again = std::mem::replace(&mut self.is_down, is_key && !is_ours);
        let counts = !is_ours && !again && is_key;
        Ok(self.key.clone().filter(|_| counts).map(Said::Pressed))
    }

    fn focus_is_ours(&self) -> bool {
        let pid = || -> Result<Option<u32>, ReplyError> {
            let focus = self.conn.get_input_focus()?.reply()?.focus;
            let name = self.conn.intern_atom(false, b"_NET_WM_PID")?.reply()?.atom;
            let pid = (self.conn)
                .get_property(false, focus, name, AtomEnum::CARDINAL, 0, 1)?
                .reply()?;
            Ok(pid.value32().and_then(|mut v| v.next()))
        };
        // No window has the keyboard, or it has just gone: not ours.
        pid().is_ok_and(|pid| pid == Some(std::process::id()))
    }

    /// Lets the last key go and takes this one: all of it or nothing.
    fn hold(&mut self, want: Option<Combo>) -> Result<Option<Said>, ReplyError> {
        self.let_go()?;
        self.is_down = false;
        self.key = want;
        let Some(key) = self.key.clone() else {
            return Ok(None);
        };
        self.find(&key)?;
        if self.codes.is_empty() {
            log::warn!(
                "{} was not taken: this keyboard has no such key",
                key.words()
            );
            return Ok(Some(Said::Refused(key)));
        }
        for &code in &self.codes {
            for &mods in &self.mods {
                let grab = self.conn.grab_key(
                    false,
                    self.root,
                    mods,
                    code,
                    GrabMode::ASYNC,
                    GrabMode::SYNC,
                )?;
                let Err(e) = grab.check() else { continue };
                let taken =
                    matches!(&e, ReplyError::X11Error(e) if e.error_kind == ErrorKind::Access);
                log::warn!("{} was not taken: {e}", key.words());
                self.let_go()?;
                return Ok(Some(match taken {
                    true => Said::Taken(key),
                    false => Said::Refused(key),
                }));
            }
        }
        Ok(Some(Said::Held(key)))
    }

    /// Lets go of every key and of the keyboard, whatever was held.
    fn give_back(&self) -> Result<(), ReplyError> {
        (self.conn)
            .ungrab_key(Grab::ANY, self.root, ModMask::ANY)?
            .check()?;
        self.conn
            .allow_events(Allow::ASYNC_KEYBOARD, x11rb::CURRENT_TIME)?
            .check()?;
        Ok(())
    }

    /// Ungrabbing what is not grabbed does nothing, and what another program
    /// grabbed stays its own.
    fn let_go(&mut self) -> Result<(), ReplyError> {
        for code in std::mem::take(&mut self.codes) {
            for &mods in &self.mods {
                self.conn.ungrab_key(code, self.root, mods)?.check()?;
            }
        }
        Ok(())
    }

    /// Where the key is on this keyboard, and its modifiers under each lock.
    fn find(&mut self, key: &Combo) -> Result<(), ReplyError> {
        let setup = self.conn.setup();
        let (first, last) = (setup.min_keycode, setup.max_keycode);
        let map = (self.conn)
            .get_keyboard_mapping(first, last - first + 1)?
            .reply()?;
        let per = usize::from(map.keysyms_per_keycode).max(1);
        let on = |sym: u32, shifted: usize| -> Vec<Keycode> {
            (map.keysyms.chunks(per).zip(first..=last))
                .filter(|(syms, _)| syms.get(shifted) == Some(&sym))
                .map(|(_, code)| code)
                .collect()
        };
        // A digit is typed with Shift on some layouts.
        self.codes = keysym(&key.key).map_or_else(Vec::new, |sym| match on(sym, 0) {
            codes if codes.is_empty() => on(sym, 1),
            codes => codes,
        });
        let held = self.conn.get_modifier_mapping()?.reply()?;
        let rows = usize::from(held.keycodes_per_modifier()).max(1);
        let carries = |sym| carries(&held.keycodes, rows, &on(sym, 0));
        match masks(key.mods, carries(ALT), carries(NUM_LOCK)) {
            Some(masks) => self.mods = masks.into_iter().map(ModMask::from).collect(),
            None => self.codes.clear(),
        }
        Ok(())
    }
}

/// The modifiers that `codes` carry: `held` is each modifier's keys in turn,
/// `rows` of them.
fn carries(held: &[Keycode], rows: usize, codes: &[Keycode]) -> u16 {
    (held.chunks(rows).enumerate())
        .filter(|(_, row)| row.iter().any(|c| codes.contains(c)))
        .fold(0, |mask, (i, _)| mask | 1 << i)
}

/// These modifiers under each lock that may be on. None on a keyboard with
/// no Alt when they need it: without it the key would be one people type.
fn masks(mods: Mods, alt: u16, num: u16) -> Option<Vec<u16>> {
    if mods.alt && alt == 0 {
        return None;
    }
    let mut mask = 0;
    for (is_on, bit) in [
        (mods.ctrl, u16::from(KeyButMask::CONTROL)),
        (mods.shift, u16::from(KeyButMask::SHIFT)),
        (mods.alt, alt),
    ] {
        if is_on {
            mask |= bit;
        }
    }
    let caps = u16::from(KeyButMask::LOCK);
    let mut out = [0, caps, num, caps | num]
        .map(|locks| mask | locks)
        .to_vec();
    out.sort_unstable();
    out.dedup();
    Some(out)
}

/// The X name of a key a global key may be on (`Combo::not_global`).
fn keysym(key: &str) -> Option<u32> {
    match key.as_bytes() {
        [c] if c.is_ascii_alphanumeric() => Some(u32::from(c.to_ascii_lowercase())),
        [b'f', n @ ..] => {
            let n: u32 = std::str::from_utf8(n).ok()?.parse().ok()?;
            (1..=24).contains(&n).then_some(0xffbd + n)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{Mods, carries, keysym, masks};

    #[test]
    fn a_global_key_has_its_x_name() {
        assert_eq!(keysym("r"), Some(0x72));
        assert_eq!(keysym("2"), Some(0x32));
        assert_eq!(keysym("f12"), Some(0xffc9));
        assert_eq!(keysym("f25"), None);
        assert_eq!(keysym("tab"), None);
    }

    #[test]
    fn its_modifiers_are_grabbed_under_every_lock_and_never_without_alt() {
        // Two keys for each of Shift, Lock, Control, Mod1 and Mod2.
        let held = [50, 62, 66, 0, 37, 105, 64, 108, 77, 0];
        let (alt, num) = (carries(&held, 2, &[64]), carries(&held, 2, &[77]));
        assert_eq!((alt, num), (8, 16));
        let alt_shift = Mods {
            ctrl: false,
            alt: true,
            shift: true,
        };
        assert_eq!(masks(alt_shift, alt, num), Some(vec![9, 11, 25, 27]));
        assert_eq!(masks(Mods::CTRL_SHIFT, alt, 0), Some(vec![5, 7]));
        assert_eq!(masks(alt_shift, 0, num), None, "Shift+R is a capital R");
    }
}
