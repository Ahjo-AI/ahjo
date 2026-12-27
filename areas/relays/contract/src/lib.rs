//! Relay wire types shared by the node and its clients. This crate does no I/O.

use ahjo_core::frame::framed;
use serde::{Deserialize, Serialize};

pub mod patch;
pub use ahjo_relay_model::*;

pub const WATCH: u8 = 0xa8;
pub const WATCH_RUNS: u8 = 0xa9;
pub const SNAPSHOT: u8 = 0xa0;
pub const RUNS_SNAPSHOT: u8 = 0xa1;
/// Every frame kind of the relays area. `0xa2` and `0xaa` are retired (a
/// run's change and its watch, for Operations) but stay the area's, so an
/// older app's watch still reaches relays, which ignores it.
pub const KINDS: ahjo_core::frame::Kinds = &[0xa0..=0xa2, 0xa8..=0xaa];
/// The frames the Relays page takes: its relays and its runs.
pub const PAGE_KINDS: ahjo_core::frame::Kinds = &[0xa0..=0xa1, 0xa8..=0xa9];

/// `0xa0` and the node's relays as JSON, or why they could not be listed.
pub fn snapshot(read: &RelaysRead) -> Vec<u8> {
    framed(SNAPSHOT, read)
}

/// `0xa1` and runs as JSON: every run at first, then each run as it changes;
/// with what of them could not be read, for as long as something cannot.
pub fn runs_snapshot(read: &RunsRead) -> Vec<u8> {
    framed(RUNS_SNAPSHOT, read)
}

pub mod error {
    pub const BAD_REQUEST: &str = "bad_request";
    pub const NOT_FOUND: &str = "not_found";
    pub const CONFLICT: &str = "conflict";
    pub const RUN_ADMISSION_FAILED: &str = "run_admission_failed";
    pub const RUN_ERROR: &str = "run_error";
    pub const RUN_FINAL: &str = "run_final";
    pub const NOT_PENDING: &str = "not_pending";
    pub const PRECONDITION_REQUIRED: &str = "precondition_required";
    pub const RELAY_EXISTS: &str = "relay_exists";
    pub const ALREADY_EXISTS: &str = "already_exists";
    pub const DUPLICATE_WIRE: &str = "duplicate_wire";
    pub const INPUT_OCCUPIED: &str = "input_occupied";
    pub const INVALID_ISSUE_REF: &str = "invalid_issue_ref";
    pub const INVALID_CODE_GATE_PROFILE: &str = "invalid_code_gate_profile";
    pub const INVALID_LEAD_SEAT: &str = "invalid_lead_seat";
    pub const INVALID_DEFINITION: &str = "invalid_definition";
    pub const INVALID_GATE_KIND: &str = "invalid_gate_kind";
    pub const INVALID_LIMIT: &str = "invalid_limit";
    pub const INVALID_RELAY_INPUT: &str = "invalid_relay_input";
    pub const INVALID_RELAY_OUTPUT: &str = "invalid_relay_output";
    pub const INVALID_CARD_RESTORE: &str = "invalid_card_restore";
    pub const COMMENT_AUTHOR_MISMATCH: &str = "comment_author_mismatch";
    pub const COMMENT_TOO_LARGE: &str = "comment_too_large";
    pub const INVALID_COMMENT_PATCH: &str = "invalid_comment_patch";
    pub const INVALID_PORT: &str = "invalid_port";
    pub const INVALID_PORT_DIRECTION: &str = "invalid_port_direction";
    pub const INVALID_SEAT_SETTINGS: &str = "invalid_seat_settings";
    pub const INVALID_TYPE_CHANGE: &str = "invalid_type_change";
    pub const IO: &str = "io";
    pub const RELATIVE_FILE_REFERENCE: &str = "relative_file_reference";
    pub const SELF_WIRE: &str = "self_wire";
    pub const SEAT_CHOICE_REQUIRED: &str = "seat_choice_required";
    pub const UNSUPPORTED_STEP_FORMATION: &str = "unsupported_step_formation";
    pub const UNSUPPORTED_SCHEMA: &str = "unsupported_schema";
    pub const INVALID_DEFINITION_SOURCE: &str = "invalid_definition_source";
}

/// Recover the structured findings carried in a rejected run's core error.
pub fn admission_findings(error: &ahjo_core::Error) -> Option<Vec<Finding>> {
    if error.code != error::RUN_ADMISSION_FAILED {
        return None;
    }
    let json = error.message.strip_prefix("run admission failed: ")?;
    serde_json::from_str(json).ok()
}

/// A watch frame carries exactly one byte; zero turns the subscription off.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Watch(pub bool);
impl Watch {
    pub fn encode(self) -> [u8; 1] {
        [u8::from(self.0)]
    }
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        match bytes {
            [value] => Some(Self(*value != 0)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RelaySnapshot {
    pub relays: Vec<RelayListing>,
}

/// The body of [`SNAPSHOT`]: `{"relays": […]}`, or `{"error": "…"}` alone when
/// the relays could not be listed. A relay that cannot be read is in the list,
/// with why in its `broken`.
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum RelaysRead {
    All(RelaySnapshot),
    Failed { error: String },
}

impl RelaysRead {
    pub fn decode(body: &[u8]) -> serde_json::Result<Self> {
        #[derive(Deserialize)]
        struct Told {
            relays: Option<Vec<RelayListing>>,
            error: Option<String>,
        }
        let told: Told = serde_json::from_slice(body)?;
        match (told.relays, told.error) {
            (_, Some(error)) => Ok(Self::Failed { error }),
            (Some(relays), None) => Ok(Self::All(RelaySnapshot { relays })),
            (None, None) => Err(serde::de::Error::missing_field("relays")),
        }
    }
}

/// The body of [`RUNS_SNAPSHOT`], for the first frame and for each change
/// after it:
///
/// - `[…]`, a list of runs, when every run of the node was read, in this
///   frame or in those before it on the same watch;
/// - `{"runs": […], "unread": [{"run_id": "…", "why": "…"}]}` while some
///   could not be: `unread` names every one that still cannot, so a run
///   neither read nor named there is gone;
/// - `{"error": "…"}` alone when the runs could not be listed.
#[derive(Clone, Debug, Serialize)]
#[serde(untagged)]
pub enum RunsRead {
    All(Vec<RunProjection>),
    Part {
        runs: Vec<RunProjection>,
        unread: Vec<UnreadRun>,
    },
    Failed {
        error: String,
    },
}

/// A run its node has but could not read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct UnreadRun {
    pub run_id: String,
    pub why: String,
}

impl RunsRead {
    pub fn decode(body: &[u8]) -> serde_json::Result<Self> {
        #[derive(Deserialize)]
        struct Told {
            #[serde(default)]
            runs: Vec<RunProjection>,
            unread: Option<Vec<UnreadRun>>,
            error: Option<String>,
        }
        if body.trim_ascii_start().first() == Some(&b'[') {
            return serde_json::from_slice(body).map(Self::All);
        }
        let told: Told = serde_json::from_slice(body)?;
        match (told.unread, told.error) {
            (_, Some(error)) => Ok(Self::Failed { error }),
            (Some(unread), None) => Ok(Self::Part {
                runs: told.runs,
                unread,
            }),
            (None, None) => Err(serde::de::Error::missing_field("unread")),
        }
    }

    /// The runs it carries; none when they could not be listed.
    pub fn runs(&self) -> Option<&[RunProjection]> {
        match self {
            Self::All(runs) | Self::Part { runs, .. } => Some(runs),
            Self::Failed { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct EditLayout {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arrange: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cards: Option<Vec<LayoutCard>>,
    /// With `cards`: false puts them back as places nobody chose by hand,
    /// as an undo of Arrange does; by hand unless said.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by_hand: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wires: Option<Vec<LayoutWire>>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct AgentSeat {
    pub dispatch_id: String,
    pub seat_id: String,
    pub node: String,
    /// The session's name.
    pub session: String,
    /// The backend session id used to open it.
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pane: Option<u32>,
    pub outcome: String,
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting: Option<SeatWait>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct SeatWait {
    pub state: String,
    pub detail: String,
    pub since: String,
    pub seq: u64,
}

pub mod commands;
pub mod document;
pub mod document_commands;
pub mod run_commands;
