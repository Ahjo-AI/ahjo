//! The terminals area's wire: binary frames on the node's socket whose
//! first byte says what they are. Numbers are little-endian. The node and
//! its clients both use these, so a changed frame fails the build on the
//! other side.

use ahjo_core::Error;
use ahjo_core::frame::Kinds;

pub mod commands;
mod down;
pub mod drawn;
pub mod sent;
pub mod session_copy;
pub mod session_name;
pub use down::{
    AgentEvent, Down, EventKind, FocusedSession, Harness, Launcher, Pane, Session, SessionList,
    SessionProject, SizingPane, decode_down, found, history_place, launcher, searched, sessions,
};

/// Every frame kind the area owns, both ways. 0x04, 0x1c, 0x1d and 0x2a (settings)
/// keep their numbers for that area, and 0x1b is free.
/// 0x17, 0x18, 0x1e, 0x1f, 0x25 and 0x2b were a session's launch, kill,
/// seen, rename, their answer and the mouse, which are commands now
/// ([`commands`]); they stay the area's, unused.
pub const KINDS: Kinds = &[0x01..=0x02, 0x10..=0x1a, 0x1e..=0x29, 0x2b..=0x2d];

/// A harness option reported by its help output.
#[derive(
    Clone, Debug, serde::Deserialize, serde::Serialize, schemars::JsonSchema, PartialEq, Eq,
)]
pub struct Flag {
    pub name: String,
    pub short: Option<String>,
    pub value: Option<String>,
    pub description: String,
    #[serde(default)]
    pub values: Vec<String>,
}

/// A pane, by its node-wide id.
pub type PaneId = u32;

/// A session command that could not do what it was asked; the message
/// says why.
pub const COMMAND_FAILED: &str = "session_failed";
/// A pane mode intercepted input or input was disabled before delivery.
pub const PANE_INPUT_BLOCKED: &str = "pane_input_blocked";

/// Words of a [`PANE_INPUT_BLOCKED`] refusal that say what is in the way is
/// something the user has not finished writing. They are not a code of their
/// own: an app older than the node waits on that code for the words to go.
pub const HALF_WRITTEN: &str = "half-written message";
/// Text may be in the pane, but submission was withheld or unconfirmed.
pub const NOT_SUBMITTED: &str = "not_submitted";
/// A send for an agent alone found none in the pane; nothing was sent.
pub const NO_AGENT: &str = "no_agent";

/// No session has the name or id that was given, or not the one created then.
pub const NO_SESSION: &str = "no_session";
/// The session has no such pane.
pub const NO_PANE: &str = "no_pane";

/// A flag catalogue request named an unconfigured harness.
pub const UNKNOWN_HARNESS: &str = "unknown_harness";
/// A configured harness binary could not be found.
pub const HARNESS_NOT_FOUND: &str = "harness_not_found";
/// A harness did not finish printing help in time.
pub const HARNESS_HELP_TIMEOUT: &str = "harness_help_timeout";
/// A harness exited unsuccessfully while printing help.
pub const HARNESS_HELP_FAILED: &str = "harness_help_failed";
/// A harness help process or its output could not be read.
pub const HARNESS_HELP_ERROR: &str = "harness_help_error";

/// A frame that cannot be read.
pub const BAD_FRAME: &str = "bad_frame";

fn bad(message: impl Into<String>) -> Error {
    Error::new(BAD_FRAME, message)
}

/// `bail!` for frames: returns a [`BAD_FRAME`] error.
macro_rules! bail {
    ($($arg:tt)*) => {
        return Err(bad(format!($($arg)*)))
    };
}

/// Client to node.
pub const SUBSCRIBE: u8 = 0x10;
pub const UNSUBSCRIBE: u8 = 0x11;
pub const INPUT: u8 = 0x12;
pub const PASTE: u8 = 0x2d;
pub const CLAIM: u8 = 0x13;
pub const RELEASE: u8 = 0x14;
pub const SEND: u8 = 0x15;
pub const OVERVIEW: u8 = 0x16;
pub const SEARCH: u8 = 0x19;
pub const HISTORY_OF: u8 = 0x1a;

/// Node to client.
pub const SESSIONS: u8 = 0x01;
pub const LAUNCHER: u8 = 0x02;
pub const SCREEN: u8 = 0x20;
pub const OUTPUT: u8 = 0x21;
pub const PANE_GONE: u8 = 0x22;
pub const DELIVERED: u8 = 0x23;
pub const THUMBNAIL: u8 = 0x24;
pub const MATCH: u8 = 0x26;
pub const SEARCHED: u8 = 0x27;
pub const HISTORY: u8 = 0x28;
pub const CLAIM_REFUSED: u8 = 0x29;
pub const INPUT_UNTAKEN: u8 = 0x2c;

/// The most text one send may deliver, by frame, command or MCP. Text
/// longer than the send's threshold (Settings, or the node's
/// `send_file_above_kib`) reaches the pane as a file the node writes.
pub const MAX_SEND: usize = 4 << 20;

/// The threshold, in KiB, above which a send goes as a file when nothing
/// sets one: `[terminals] send_file_above_kib` and the app's Settings start
/// here.
pub const SEND_FILE_ABOVE_KIB: u32 = 16;

/// A send frame's flags: press Enter after the paste; wait until the pane
/// is ready; a threshold follows.
const SEND_ENTER: u8 = 1;
const SEND_READY: u8 = 2;
const SEND_ABOVE: u8 = 4;

/// A frame from the client.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Up {
    Subscribe(PaneId),
    Unsubscribe(PaneId),
    Input(PaneId, Vec<u8>),
    /// Clipboard text in the key stream. The pane chooses bracketing.
    Paste(PaneId, String),
    /// Take the sizing seat for the pane's session at this grid (cols, rows).
    Claim(PaneId, u16, u16),
    Release(PaneId),
    /// Deliver text into the pane's prompt as a paste, then press Enter if
    /// asked. `id` comes back in the delivered frame. `ready`: the pane was
    /// just launched, so wait until it is ready for a paste (#242). Text
    /// longer than `above` bytes (the node's threshold when `None`) goes as
    /// a file, its path pasted instead.
    Send {
        pane: PaneId,
        id: u32,
        enter: bool,
        ready: bool,
        above: Option<u32>,
        text: String,
    },
    /// Start (true) or stop the overview's thumbnails. No pane.
    Overview(bool),
    /// Search every pane's scrollback; an empty query stops the search
    /// running. No pane; matches and the end carry `id`.
    Search {
        id: u32,
        query: String,
    },
    /// The pane's whole history and screen, to show read-only.
    History {
        pane: PaneId,
        id: u32,
    },
}

pub fn decode_up(frame: &[u8]) -> Result<Up, Error> {
    let Some((&kind, rest)) = frame.split_first() else {
        bail!("empty frame");
    };
    match kind {
        OVERVIEW => {
            let [on] = rest else {
                bail!("frame 0x{kind:02x} needs one byte");
            };
            return Ok(Up::Overview(*on != 0));
        }
        SEARCH => {
            if rest.len() < 4 {
                bail!("search frame has no id");
            }
            return Ok(Up::Search {
                id: u32::from_le_bytes(rest[..4].try_into().unwrap()),
                query: String::from_utf8(rest[4..].to_vec())
                    .map_err(|_| bad("query is not UTF-8"))?,
            });
        }
        _ => {}
    }
    if rest.len() < 4 {
        bail!("frame 0x{kind:02x} has no pane id");
    }
    let pane = u32::from_le_bytes(rest[..4].try_into().unwrap());
    let body = &rest[4..];
    Ok(match kind {
        SUBSCRIBE => Up::Subscribe(pane),
        UNSUBSCRIBE => Up::Unsubscribe(pane),
        INPUT => Up::Input(pane, body.to_vec()),
        PASTE => Up::Paste(
            pane,
            String::from_utf8(body.to_vec()).map_err(|_| bad("paste is not UTF-8"))?,
        ),
        CLAIM if body.len() == 4 => Up::Claim(
            pane,
            u16::from_le_bytes([body[0], body[1]]),
            u16::from_le_bytes([body[2], body[3]]),
        ),
        CLAIM => bail!("claim frame needs cols and rows"),
        RELEASE => Up::Release(pane),
        HISTORY_OF if body.len() == 4 => Up::History {
            pane,
            id: u32::from_le_bytes(body.try_into().unwrap()),
        },
        HISTORY_OF => bail!("history frame needs an id"),
        SEND => {
            if body.len() < 5 {
                bail!("send frame needs an id and flags");
            }
            let flags = body[4];
            // A frame with no threshold of its own: its text starts at once
            // and the node's threshold holds.
            let (above, text) = match flags & SEND_ABOVE != 0 {
                true if body.len() < 9 => bail!("send frame needs its threshold"),
                true => (
                    Some(u32::from_le_bytes(body[5..9].try_into().unwrap())),
                    &body[9..],
                ),
                false => (None, &body[5..]),
            };
            if text.len() > MAX_SEND {
                bail!("send frame carries more than {MAX_SEND} bytes");
            }
            Up::Send {
                pane,
                id: u32::from_le_bytes(body[..4].try_into().unwrap()),
                enter: flags & SEND_ENTER != 0,
                ready: flags & SEND_READY != 0,
                above,
                text: String::from_utf8(text.to_vec())
                    .map_err(|_| bad("send text is not UTF-8"))?,
            }
        }
        _ => bail!("unknown frame type 0x{kind:02x}"),
    })
}

pub fn encode_up(up: &Up) -> Vec<u8> {
    let body_bytes;
    let (kind, pane, body): (u8, PaneId, &[u8]) = match up {
        Up::Subscribe(pane) => (SUBSCRIBE, *pane, &[]),
        Up::Unsubscribe(pane) => (UNSUBSCRIBE, *pane, &[]),
        Up::Input(pane, data) => (INPUT, *pane, data),
        Up::Paste(pane, text) => (PASTE, *pane, text.as_bytes()),
        Up::Claim(pane, cols, rows) => {
            body_bytes = [cols.to_le_bytes(), rows.to_le_bytes()].concat();
            (CLAIM, *pane, &body_bytes)
        }
        Up::Release(pane) => (RELEASE, *pane, &[]),
        Up::Send {
            pane,
            id,
            enter,
            ready,
            above,
            text,
        } => {
            let flags = if *enter { SEND_ENTER } else { 0 }
                | if *ready { SEND_READY } else { 0 }
                | if above.is_some() { SEND_ABOVE } else { 0 };
            let above = above.map(u32::to_le_bytes);
            body_bytes = [
                &id.to_le_bytes()[..],
                &[flags],
                above.as_ref().map_or(&[][..], |a| &a[..]),
                text.as_bytes(),
            ]
            .concat();
            (SEND, *pane, &body_bytes)
        }
        Up::Overview(on) => return vec![OVERVIEW, u8::from(*on)],
        Up::Search { id, query } => {
            return [&[SEARCH][..], &id.to_le_bytes(), query.as_bytes()].concat();
        }
        Up::History { pane, id } => {
            body_bytes = id.to_le_bytes().to_vec();
            (HISTORY_OF, *pane, &body_bytes[..])
        }
    };
    let mut frame = Vec::with_capacity(5 + body.len());
    frame.push(kind);
    frame.extend_from_slice(&pane.to_le_bytes());
    frame.extend_from_slice(body);
    frame
}

/// One launch, as the app asks for it and the node's hub makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub harness: String,
    pub folder: String,
    pub name: String,
    /// The whole flag line, as edited; empty for none.
    pub flags: String,
    /// Whose tmux server it starts on; empty for the service user's own.
    pub user: String,
    /// Install the harness's completion hooks, if it takes them
    /// (the node's agent events).
    pub install_completion_hooks: bool,
    /// The grid of the window it is launched into, which its window is
    /// given at creation instead of the launcher's size (#161). `None` for
    /// a launch into no window.
    pub size: Option<(u16, u16)>,
    /// The issue the session is started for, which marks it.
    pub issue: Option<String>,
}

/// Why what a client typed went nowhere.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Untaken {
    /// The agent it was typed for has quit (0). What it types on goes nowhere
    /// too, until it pauses.
    AgentQuit = 0,
    /// It waited behind a text that someone else gave up with Ctrl+C (1).
    GivenUp = 1,
    /// The terminal's server did not answer, and no more could wait for it
    /// (2). What it types on goes nowhere too, until it pauses.
    NoAnswer = 2,
    /// It was a paste, and tmux would not put it in: a mode such as copy mode
    /// takes the terminal's input, or the terminal takes none (3).
    Refused = 3,
}

/// `0x2c`, pane, why u8: what the client typed there went nowhere.
pub fn input_untaken(pane: PaneId, why: Untaken) -> Vec<u8> {
    [&[INPUT_UNTAKEN][..], &pane.to_le_bytes(), &[why as u8]].concat()
}

/// A sizing claim was refused, with the pane id and an explanation.
pub fn claim_refused(pane: PaneId, reason: &str) -> Vec<u8> {
    [&[CLAIM_REFUSED][..], &pane.to_le_bytes(), reason.as_bytes()].concat()
}

/// `0x28`, id u32, pane u32, ok u8, then the pane's history and screen with
/// colour escapes, one line per row, rows separated by LF.
pub fn history(id: u32, pane: PaneId, capture: Option<&str>) -> Vec<u8> {
    [
        &[HISTORY][..],
        &id.to_le_bytes(),
        &pane.to_le_bytes(),
        &[u8::from(capture.is_some())],
        capture.unwrap_or("").as_bytes(),
    ]
    .concat()
}

/// `0x20`, pane, cols u16, rows u16, then bytes to draw on a reset terminal.
pub fn screen(pane: PaneId, cols: u16, rows: u16, bytes: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(9 + bytes.len());
    frame.push(SCREEN);
    frame.extend_from_slice(&pane.to_le_bytes());
    frame.extend_from_slice(&cols.to_le_bytes());
    frame.extend_from_slice(&rows.to_le_bytes());
    frame.extend_from_slice(bytes);
    frame
}

/// `0x21`, pane, then the bytes the pane wrote.
pub fn output(pane: PaneId, bytes: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(5 + bytes.len());
    frame.push(OUTPUT);
    frame.extend_from_slice(&pane.to_le_bytes());
    frame.extend_from_slice(bytes);
    frame
}

/// What became of a send, as the delivered frame says it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    /// Nothing went in (0).
    Failed = 0,
    /// tmux took the text and its Enter (1). Delivered, not read.
    Delivered = 1,
    /// The text went in and its Enter did not, or a just-launched pane
    /// never got ready for it (2): look before sending again.
    Unknown = 2,
}

/// `0x23`, pane, id u32, outcome u8: what became of send frame `id`.
pub fn delivered(pane: PaneId, id: u32, outcome: Outcome) -> Vec<u8> {
    let mut frame = vec![DELIVERED];
    frame.extend_from_slice(&pane.to_le_bytes());
    frame.extend_from_slice(&id.to_le_bytes());
    frame.push(outcome as u8);
    frame
}

/// `0x24`, pane, cols u16, rows u16, then the pane's visible rows as UTF-8
/// text, one line per row.
pub fn thumbnail(pane: PaneId, cols: u16, rows: u16, text: &str) -> Vec<u8> {
    let mut frame = Vec::with_capacity(9 + text.len());
    frame.push(THUMBNAIL);
    frame.extend_from_slice(&pane.to_le_bytes());
    frame.extend_from_slice(&cols.to_le_bytes());
    frame.extend_from_slice(&rows.to_le_bytes());
    frame.extend_from_slice(text.as_bytes());
    frame
}

/// `0x22`, pane: the pane no longer exists.
pub fn pane_gone(pane: PaneId) -> Vec<u8> {
    let mut frame = vec![PANE_GONE];
    frame.extend_from_slice(&pane.to_le_bytes());
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_area_owns_every_kind_it_sends_and_takes() {
        for kind in [
            SUBSCRIBE,
            UNSUBSCRIBE,
            INPUT,
            PASTE,
            CLAIM,
            RELEASE,
            SEND,
            OVERVIEW,
            SEARCH,
            HISTORY_OF,
            SESSIONS,
            LAUNCHER,
            SCREEN,
            OUTPUT,
            PANE_GONE,
            DELIVERED,
            THUMBNAIL,
            MATCH,
            SEARCHED,
            HISTORY,
            CLAIM_REFUSED,
            INPUT_UNTAKEN,
        ] {
            assert!(ahjo_core::frame::owns(KINDS, kind), "{kind:#04x}");
        }
        for kind in [0x00, 0x04, 0x1b, 0x1c, 0x1d, 0x2a, 0x30] {
            assert!(!ahjo_core::frame::owns(KINDS, kind), "{kind:#04x}");
        }
    }

    #[test]
    fn up_frames_round_trip() {
        for up in [
            Up::Subscribe(7),
            Up::Unsubscribe(70000),
            Up::Input(3, b"ls\r".to_vec()),
            Up::Input(3, vec![]),
            Up::Paste(3, "å\r\n二".into()),
            Up::Claim(4, 200, 50),
            Up::Release(4),
            Up::Send {
                pane: 5,
                id: 9,
                enter: true,
                ready: false,
                above: None,
                text: "two\nlines é".into(),
            },
            Up::Send {
                pane: 5,
                id: 10,
                enter: false,
                ready: true,
                above: Some(16 * 1024),
                text: "into a new agent".into(),
            },
            Up::Overview(true),
            Up::Overview(false),
            Up::Search {
                id: 5,
                query: "erreur é".into(),
            },
            Up::History { pane: 6, id: 7 },
        ] {
            assert_eq!(decode_up(&encode_up(&up)).unwrap(), up);
        }
    }

    /// The app's encoders, carried as bytes: what a client puts on the wire.
    #[test]
    fn encodes_send() {
        let send = |id, enter, ready, above| {
            encode_up(&Up::Send {
                pane: 3,
                id,
                enter,
                ready,
                above,
                text: "go".into(),
            })
        };
        let f = send(11, true, false, None);
        assert_eq!(f[0], SEND);
        assert_eq!(&f[1..5], &3u32.to_le_bytes());
        assert_eq!(&f[5..9], &11u32.to_le_bytes());
        assert_eq!(f[9], 1);
        assert_eq!(&f[10..], b"go");
        assert_eq!(send(12, false, true, None)[9], 2);
        let f = send(13, true, false, Some(2048));
        assert_eq!(f[9], 1 | 4);
        assert_eq!(&f[10..14], &2048u32.to_le_bytes());
        assert_eq!(&f[14..], b"go");
    }

    #[test]
    fn rejects_short_and_unknown_frames() {
        assert!(decode_up(&[]).is_err());
        assert!(decode_up(&[SUBSCRIBE, 1, 0]).is_err());
        assert!(decode_up(&[0x7f, 1, 0, 0, 0]).is_err());
        assert!(decode_up(&[CLAIM, 1, 0, 0, 0, 80, 0]).is_err());
        assert!(decode_up(&[SEND, 1, 0, 0, 0, 9, 0, 0, 0]).is_err());
        assert!(decode_up(&[SEND, 1, 0, 0, 0, 9, 0, 0, 0, 0, 0xff]).is_err());
        assert!(decode_up(&[SEND, 1, 0, 0, 0, 9, 0, 0, 0, 4, 0, 8]).is_err());
        assert!(decode_up(&[OVERVIEW]).is_err());
        assert!(decode_up(&[OVERVIEW, 1, 0]).is_err());
        // A session's launch, kill, rename, seen and mouse are commands:
        // their old frames are refused.
        for kind in [0x17, 0x18, 0x1e, 0x1f, 0x2b] {
            let frame = [&[kind, 1, 0, 0, 0][..], b"$3\0x"].concat();
            assert!(decode_up(&frame).is_err(), "{kind:#04x}");
        }
    }

    #[test]
    fn encodes_screen_and_output() {
        assert_eq!(
            screen(0x0102_0304, 200, 50, b"x"),
            vec![SCREEN, 4, 3, 2, 1, 200, 0, 50, 0, b'x']
        );
        assert_eq!(output(1, b"ab"), vec![OUTPUT, 1, 0, 0, 0, b'a', b'b']);
        assert_eq!(pane_gone(2), vec![PANE_GONE, 2, 0, 0, 0]);
        assert_eq!(
            thumbnail(3, 80, 2, "a\n"),
            vec![THUMBNAIL, 3, 0, 0, 0, 80, 0, 2, 0, b'a', b'\n']
        );
        assert_eq!(
            delivered(2, 7, Outcome::Delivered),
            vec![DELIVERED, 2, 0, 0, 0, 7, 0, 0, 0, 1]
        );
        assert_eq!(
            delivered(2, 7, Outcome::Unknown),
            vec![DELIVERED, 2, 0, 0, 0, 7, 0, 0, 0, 2]
        );
    }
}
