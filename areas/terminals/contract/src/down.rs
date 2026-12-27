//! Node to client: the frames the node sends, and the JSON its sessions
//! and launcher frames carry, as the node writes them and a client reads
//! them.

use ahjo_core::json::push_string;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{
    CLAIM_REFUSED, DELIVERED, HISTORY, INPUT_UNTAKEN, LAUNCHER, MATCH, OUTPUT, Outcome, PANE_GONE,
    PaneId, SCREEN, SEARCHED, SESSIONS, THUMBNAIL, Untaken,
};

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Pane {
    pub id: PaneId,
    pub cols: u16,
    pub rows: u16,
    /// The foreground program in this pane, when the node reports it.
    #[serde(default)]
    pub command: Option<String>,
    /// The screen asks the user something: the question, or "" when it
    /// isn't on screen. Absent when the pane isn't waiting.
    #[serde(default)]
    pub waiting: Option<String>,
}

/// Who holds a session's sizing seat, as the node tells one client.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum SizingPane {
    Mine,
    Other,
}

/// Every session the app follows, across nodes, as the Sessions page last
/// heard them: the read model it publishes for other pages
/// (`ahjo_app_kit::Host::model`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SessionList {
    pub sessions: Vec<Session>,
    /// The session shown in the focused terminal tile, if one is bound.
    pub focused: Option<FocusedSession>,
}

/// A focused session's identity across nodes and tmux servers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FocusedSession {
    pub node: String,
    pub user: String,
    pub name: String,
}

/// The project a session belongs to: the one holding the folder it was
/// started in.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize, JsonSchema)]
pub struct SessionProject {
    pub folder: String,
    /// The name its store gives, else its folder's.
    pub name: String,
}

/// A session as one node lists it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Session {
    /// Which node listed it: the client sets this, the node does not send it.
    #[serde(skip)]
    pub node: String,
    /// tmux's id, like `$3`, or `$3@alice` on another Unix user's server.
    pub id: String,
    pub name: String,
    /// When tmux made it, in seconds since 1970. With its id, what tells it
    /// from a session of a tmux started again, which numbers from the start.
    /// `None` until the node has read it, and from one too old to say.
    #[serde(default)]
    pub created: Option<i64>,
    #[serde(default)]
    pub user: Option<String>,
    #[serde(default)]
    pub panes: Vec<Pane>,
    #[serde(default)]
    pub seat: Option<SizingPane>,
    #[serde(default)]
    pub windows: Option<u32>,
    /// Clients attached other than nodes of Ahjo, such as an SSH session.
    /// Left out until it is counted anew after this client connected: an
    /// older count may lack one who attached since.
    #[serde(default)]
    pub foreign: Option<u32>,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub mouse: Option<bool>,
    #[serde(default)]
    pub active: Option<bool>,
    #[serde(default)]
    pub last: Option<u64>,
    /// What its active pane runs, as tmux names it.
    #[serde(default)]
    pub command: Option<String>,
    /// Its active pane's folder.
    #[serde(default)]
    pub cwd: Option<String>,
    /// The folder it was started in. `None` from a node too old to say.
    #[serde(default)]
    pub launch_folder: Option<String>,
    /// The project holding that folder. `None` in no project, and until the
    /// node has found its projects.
    #[serde(default)]
    pub project: Option<SessionProject>,
    /// The issue it works on, by its canonical reference.
    #[serde(default)]
    pub issue: Option<String>,
    /// It was started for that issue alone.
    #[serde(default)]
    pub dedicated: bool,
    /// Either folder is in a private workspace, as the node's shared list
    /// names them (`[terminals] private_workspaces`). A report does not ask
    /// (ADR 0008); an app from before that still does. `None` from a node
    /// too old to say, which a reader takes as private.
    #[serde(default)]
    pub private: Option<bool>,
    /// Its tmux server does not answer: the rest is as it last was. Said
    /// only while it is so; an older reader passes over it.
    #[serde(default)]
    pub silent: bool,
    /// What its agent last reported through its hooks.
    #[serde(default)]
    pub event: Option<AgentEvent>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum EventKind {
    Finished,
    NeedsInput,
}

/// A session's last agent event (docs/protocol.md, Agent events).
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct AgentEvent {
    pub kind: EventKind,
    /// When the node heard it, Unix ms: with the session, what makes it this
    /// event rather than the one before.
    pub at: u64,
    pub seen: bool,
    #[serde(default)]
    pub summary: String,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Harness {
    pub id: String,
    /// The program; empty for the shell.
    pub command: String,
    pub flags: String,
}

/// What a node's launcher offers.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
pub struct Launcher {
    pub harnesses: Vec<Harness>,
    pub folders: Vec<String>,
    pub cols: u16,
    pub rows: u16,
    #[serde(default)]
    pub users: Vec<String>,
    /// Why a launch asked to notify gets no completion hooks on this node.
    #[serde(default)]
    pub notify_off: Option<String>,
    /// The folder `~` names for the node's own user, when the node says.
    #[serde(default)]
    pub home: Option<String>,
}

/// A frame from the node.
#[derive(Clone, Debug, PartialEq)]
pub enum Down {
    Sessions(Vec<Session>),
    Launcher(Launcher),
    Screen {
        pane: PaneId,
        cols: u16,
        rows: u16,
        bytes: Vec<u8>,
    },
    Output {
        pane: PaneId,
        bytes: Vec<u8>,
    },
    PaneGone(PaneId),
    Delivered {
        id: u32,
        outcome: Outcome,
    },
    Thumbnail {
        pane: PaneId,
        cols: u16,
        rows: u16,
        text: String,
    },
    Match {
        id: u32,
        pane: PaneId,
        line: u32,
        context: [String; 3],
    },
    Searched {
        id: u32,
        matches: u32,
        panes: u32,
        truncated: bool,
    },
    History {
        id: u32,
        pane: PaneId,
        text: Option<String>,
    },
    ClaimRefused {
        pane: PaneId,
        reason: String,
    },
    /// What the client typed into the pane went nowhere.
    InputUntaken {
        pane: PaneId,
        why: Untaken,
    },
}

impl SizingPane {
    fn word(self) -> &'static str {
        match self {
            SizingPane::Mine => "mine",
            SizingPane::Other => "other",
        }
    }
}

impl EventKind {
    pub fn word(self) -> &'static str {
        match self {
            EventKind::Finished => "finished",
            EventKind::NeedsInput => "needs-input",
        }
    }
}

/// `0x01` and a JSON array: `[{"id":"$0","name":"a","panes":[{"id":1,"cols":80,"rows":24}]}]`,
/// each field that is `None` left out. `node` is not sent.
pub fn sessions(sessions: &[Session]) -> Vec<u8> {
    let mut json = String::from("[");
    for (i, session) in sessions.iter().enumerate() {
        if i > 0 {
            json.push(',');
        }
        json.push_str("{\"id\":");
        push_string(&mut json, &session.id);
        json.push_str(",\"name\":");
        push_string(&mut json, &session.name);
        if let Some(user) = &session.user {
            json.push_str(",\"user\":");
            push_string(&mut json, user);
        }
        json.push_str(",\"panes\":[");
        for (j, pane) in session.panes.iter().enumerate() {
            if j > 0 {
                json.push(',');
            }
            json.push_str(&format!(
                "{{\"id\":{},\"cols\":{},\"rows\":{}",
                pane.id, pane.cols, pane.rows
            ));
            if let Some(command) = &pane.command {
                json.push_str(",\"command\":");
                push_string(&mut json, command);
            }
            if let Some(question) = &pane.waiting {
                json.push_str(",\"waiting\":");
                push_string(&mut json, question);
            }
            json.push('}');
        }
        json.push(']');
        if let Some(seat) = session.seat {
            json.push_str(&format!(",\"seat\":\"{}\"", seat.word()));
        }
        let facts = [
            ("windows", session.windows.map(|n| n.to_string())),
            ("foreign", session.foreign.map(|n| n.to_string())),
            ("pinned", session.pinned.map(|b| b.to_string())),
            ("mouse", session.mouse.map(|b| b.to_string())),
        ];
        for (name, value) in facts {
            if let Some(value) = value {
                json.push_str(&format!(",\"{name}\":{value}"));
            }
        }
        if let Some(command) = &session.command {
            json.push_str(",\"command\":");
            push_string(&mut json, command);
        }
        if let Some(cwd) = &session.cwd {
            json.push_str(",\"cwd\":");
            push_string(&mut json, cwd);
        }
        if let Some(folder) = &session.launch_folder {
            json.push_str(",\"launch_folder\":");
            push_string(&mut json, folder);
        }
        if let Some(project) = &session.project {
            json.push_str(",\"project\":{\"folder\":");
            push_string(&mut json, &project.folder);
            json.push_str(",\"name\":");
            push_string(&mut json, &project.name);
            json.push('}');
        }
        if let Some(issue) = &session.issue {
            json.push_str(",\"issue\":");
            push_string(&mut json, issue);
        }
        if session.dedicated {
            json.push_str(",\"dedicated\":true");
        }
        if let Some(created) = session.created {
            json.push_str(&format!(",\"created\":{created}"));
        }
        if let Some(private) = session.private {
            json.push_str(&format!(",\"private\":{private}"));
        }
        if session.silent {
            json.push_str(",\"silent\":true");
        }
        if let Some(active) = session.active {
            json.push_str(&format!(",\"active\":{active}"));
        }
        if let Some(last) = session.last {
            json.push_str(&format!(",\"last\":{last}"));
        }
        if let Some(event) = &session.event {
            json.push_str(&format!(
                ",\"event\":{{\"kind\":\"{}\",\"at\":{},\"seen\":{}",
                event.kind.word(),
                event.at,
                event.seen
            ));
            if !event.summary.is_empty() {
                json.push_str(",\"summary\":");
                push_string(&mut json, &event.summary);
            }
            json.push('}');
        }
        json.push('}');
    }
    json.push(']');
    [&[SESSIONS][..], json.as_bytes()].concat()
}

/// `0x02` and the launcher as JSON:
/// `{"harnesses":[{"id":…,"command":…,"flags":…}],"folders":[…],"cols":…,"rows":…}`,
/// then `"home"`, `"users"` and `"notify_off"` when there are any.
pub fn launcher(launcher: &Launcher) -> Vec<u8> {
    let mut json = String::from("{\"harnesses\":[");
    for (i, harness) in launcher.harnesses.iter().enumerate() {
        if i > 0 {
            json.push(',');
        }
        json.push_str("{\"id\":");
        push_string(&mut json, &harness.id);
        json.push_str(",\"command\":");
        push_string(&mut json, &harness.command);
        json.push_str(",\"flags\":");
        push_string(&mut json, &harness.flags);
        json.push('}');
    }
    json.push_str("],\"folders\":[");
    for (i, folder) in launcher.folders.iter().enumerate() {
        if i > 0 {
            json.push(',');
        }
        push_string(&mut json, folder);
    }
    json.push_str(&format!(
        "],\"cols\":{},\"rows\":{}",
        launcher.cols, launcher.rows
    ));
    if let Some(home) = &launcher.home {
        json.push_str(",\"home\":");
        push_string(&mut json, home);
    }
    if !launcher.users.is_empty() {
        json.push_str(",\"users\":[");
        for (i, user) in launcher.users.iter().enumerate() {
            if i > 0 {
                json.push(',');
            }
            push_string(&mut json, user);
        }
        json.push(']');
    }
    if let Some(why) = &launcher.notify_off {
        json.push_str(",\"notify_off\":");
        push_string(&mut json, why);
    }
    json.push('}');
    [&[LAUNCHER][..], json.as_bytes()].concat()
}

/// `0x26`, search id u32, pane u32, line u32, then UTF-8 `before\nline\nafter`.
/// `line` counts from the pane's oldest history line.
pub fn found(id: u32, pane: PaneId, line: u32, context: &[String]) -> Vec<u8> {
    [
        &[MATCH][..],
        &id.to_le_bytes(),
        &pane.to_le_bytes(),
        &line.to_le_bytes(),
        context.join("\n").as_bytes(),
    ]
    .concat()
}

/// `0x27`, search id u32, matches u32, panes u32, truncated u8: the search
/// has ended, having read this many panes.
pub fn searched(id: u32, matches: u32, panes: u32, truncated: bool) -> Vec<u8> {
    [
        &[SEARCHED][..],
        &id.to_le_bytes(),
        &matches.to_le_bytes(),
        &panes.to_le_bytes(),
        &[u8::from(truncated)],
    ]
    .concat()
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn text(b: &[u8], at: usize) -> String {
    String::from_utf8_lossy(b.get(at..).unwrap_or_default()).into_owned()
}

/// The id and pane of a [`HISTORY`] frame that holds one, from its body
/// without reading the text.
pub fn history_place(b: &[u8]) -> Option<(u32, PaneId)> {
    (*b.get(8)? == 1).then_some((u32_at(b, 0)?, u32_at(b, 4)?))
}

/// Reads a frame from the node, its kind byte and body apart. Unknown or
/// short frames are `None`.
pub fn decode_down(kind: u8, b: &[u8]) -> Option<Down> {
    Some(match kind {
        SESSIONS => Down::Sessions(serde_json::from_slice(b).ok()?),
        LAUNCHER => Down::Launcher(serde_json::from_slice(b).ok()?),
        SCREEN => Down::Screen {
            pane: u32_at(b, 0)?,
            cols: u16_at(b, 4)?,
            rows: u16_at(b, 6)?,
            bytes: b.get(8..)?.to_vec(),
        },
        OUTPUT => Down::Output {
            pane: u32_at(b, 0)?,
            bytes: b.get(4..)?.to_vec(),
        },
        PANE_GONE => Down::PaneGone(u32_at(b, 0)?),
        DELIVERED => Down::Delivered {
            id: u32_at(b, 4)?,
            outcome: match *b.get(8)? {
                0 => Outcome::Failed,
                1 => Outcome::Delivered,
                _ => Outcome::Unknown,
            },
        },
        THUMBNAIL => Down::Thumbnail {
            pane: u32_at(b, 0)?,
            cols: u16_at(b, 4)?,
            rows: u16_at(b, 6)?,
            text: text(b, 8),
        },
        MATCH => {
            let all = text(b, 12);
            let mut lines = all.splitn(3, '\n').map(str::to_string);
            let context = [
                lines.next().unwrap_or_default(),
                lines.next().unwrap_or_default(),
                lines.next().unwrap_or_default(),
            ];
            Down::Match {
                id: u32_at(b, 0)?,
                pane: u32_at(b, 4)?,
                line: u32_at(b, 8)?,
                context,
            }
        }
        SEARCHED => Down::Searched {
            id: u32_at(b, 0)?,
            matches: u32_at(b, 4)?,
            panes: u32_at(b, 8)?,
            truncated: *b.get(12)? == 1,
        },
        HISTORY => Down::History {
            id: u32_at(b, 0)?,
            pane: u32_at(b, 4)?,
            text: (*b.get(8)? == 1).then(|| text(b, 9)),
        },
        CLAIM_REFUSED => Down::ClaimRefused {
            pane: u32_at(b, 0)?,
            reason: text(b, 4),
        },
        INPUT_UNTAKEN => Down::InputUntaken {
            pane: u32_at(b, 0)?,
            why: match b.get(4)? {
                0 => Untaken::AgentQuit,
                1 => Untaken::GivenUp,
                2 => Untaken::NoAnswer,
                3 => Untaken::Refused,
                _ => return None,
            },
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{INPUT, Up, delivered, encode_up, screen};

    /// A whole frame, as it came off the socket.
    fn decode(f: &[u8]) -> Option<Down> {
        let (&kind, body) = f.split_first()?;
        decode_down(kind, body)
    }

    #[test]
    fn decodes_each_outcome_of_a_send() {
        for outcome in [Outcome::Failed, Outcome::Delivered, Outcome::Unknown] {
            assert_eq!(
                decode(&delivered(3, 9, outcome)),
                Some(Down::Delivered { id: 9, outcome })
            );
        }
        let mut f = delivered(3, 9, Outcome::Unknown);
        f[9] = 7;
        assert_eq!(
            decode(&f),
            Some(Down::Delivered {
                id: 9,
                outcome: Outcome::Unknown
            }),
            "an outcome it does not know is unknown"
        );
    }

    #[test]
    fn decodes_each_reason_keys_went_nowhere() {
        for why in [
            Untaken::AgentQuit,
            Untaken::GivenUp,
            Untaken::NoAnswer,
            Untaken::Refused,
        ] {
            let told = decode(&crate::input_untaken(7, why));
            assert!(matches!(told, Some(Down::InputUntaken { pane: 7, why: w }) if w == why));
        }
    }

    #[test]
    fn decodes_a_screen_and_output() {
        assert_eq!(
            decode(&screen(7, 120, 40, b"hi")),
            Some(Down::Screen {
                pane: 7,
                cols: 120,
                rows: 40,
                bytes: b"hi".to_vec()
            })
        );
        let input = encode_up(&Up::Input(7, b"x".to_vec()));
        assert_eq!(input[0], INPUT);
        assert!(
            decode(&input).is_none(),
            "an up frame kind is not a down frame"
        );
    }

    #[test]
    fn a_silent_server_is_said_only_while_it_is() {
        let session = |silent| Session {
            id: "$1".into(),
            name: "a".into(),
            silent,
            ..Session::default()
        };
        let listed = [session(true), session(false)];
        let frame = sessions(&listed);
        assert_eq!(decode(&frame), Some(Down::Sessions(listed.to_vec())));
        let said = String::from_utf8_lossy(&frame).matches("silent").count();
        assert_eq!(said, 1, "a frame without it is as it was");
    }

    #[test]
    fn decodes_sessions_with_their_facts() {
        let json = br#"[{"id":"$3@alice","name":"build","user":"alice","panes":[{"id":4,"cols":80,"rows":24,"waiting":""}],"seat":"other","foreign":1,"active":true,"last":5,"event":{"kind":"needs-input","at":9,"seen":false}}]"#;
        let mut f = vec![SESSIONS];
        f.extend_from_slice(json);
        let Some(Down::Sessions(list)) = decode(&f) else {
            panic!("not sessions")
        };
        assert_eq!(list[0].user.as_deref(), Some("alice"));
        assert_eq!(list[0].panes[0].waiting.as_deref(), Some(""));
        assert_eq!(list[0].seat, Some(SizingPane::Other));
        assert_eq!(list[0].foreign, Some(1));
        let event = list[0].event.as_ref().unwrap();
        assert_eq!(
            (event.kind, event.at, event.summary.as_str()),
            (EventKind::NeedsInput, 9, "")
        );
    }

    #[test]
    fn decodes_a_match_with_three_lines_of_context() {
        let mut f = vec![MATCH];
        for n in [9u32, 4, 120] {
            f.extend_from_slice(&n.to_le_bytes());
        }
        f.extend_from_slice(b"before\nhit\nafter");
        assert_eq!(
            decode(&f),
            Some(Down::Match {
                id: 9,
                pane: 4,
                line: 120,
                context: ["before".into(), "hit".into(), "after".into()]
            })
        );
    }

    #[test]
    fn a_short_frame_is_not_a_frame() {
        assert_eq!(decode(&[]), None);
    }
}
