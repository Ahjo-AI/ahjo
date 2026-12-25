//! View control's frames (`ahjo_core::frame::VIEW`): an app says which page
//! it shows, the node sends it a view command, and the app answers it.
//! Numbers are little-endian.

use serde_json::Value;

use crate::commands::View;

/// The key in a `tools/call` request's `_meta` by which another app (or a
/// try of a commit, `try-windows`) says that it acts as the user. A call
/// without it is an agent's.
pub const BY_USER: &str = "ahjo/by-user";

/// What an app shows, up: its [`View`] as JSON.
pub const SHOWN: u8 = 0xb0;
/// An app's answer to a view command, up: the command's id, then JSON.
pub const DONE: u8 = 0xb1;
/// A view command, down: its id, then JSON.
pub const COMMAND: u8 = 0xb8;

/// `0xb0` and the page the app shows.
pub fn shown(view: &View) -> Vec<u8> {
    crate::frame::framed(SHOWN, view)
}

/// `0xb1`, id u32, then the app's answer to view command `id`.
pub fn done(id: u32, answer: &Value) -> Vec<u8> {
    [
        &[DONE][..],
        &id.to_le_bytes(),
        answer.to_string().as_bytes(),
    ]
    .concat()
}

/// `0xb8`, id u32, then the command.
pub fn command(id: u32, command: &Value) -> Vec<u8> {
    [
        &[COMMAND][..],
        &id.to_le_bytes(),
        command.to_string().as_bytes(),
    ]
    .concat()
}

/// A command's or an answer's body: its id, then its JSON. `None` if too
/// short.
pub fn read_id(body: &[u8]) -> Option<(u32, &[u8])> {
    let id = u32::from_le_bytes(body.get(..4)?.try_into().ok()?);
    Some((id, &body[4..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_frames_carry_an_id_and_json() {
        assert_eq!(shown(&View { page: None }), b"\xb0{\"page\":null}");
        let done = done(7, &serde_json::json!({ "ok": true }));
        assert_eq!(done[0], DONE);
        assert_eq!(read_id(&done[1..]), Some((7, &br#"{"ok":true}"#[..])));
        let down = command(9, &serde_json::json!({ "do": "close" }));
        assert_eq!(down[0], COMMAND);
        assert_eq!(read_id(&down[1..]), Some((9, &br#"{"do":"close"}"#[..])));
        assert_eq!(read_id(&[1, 0, 0]), None);
    }
}
