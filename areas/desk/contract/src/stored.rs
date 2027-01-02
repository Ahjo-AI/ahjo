//! Answers the user stores without sending, and what becomes of them. Only
//! what the user answers in uses these: no `desk` command and no tool of a
//! chat shows a stored answer, and to every agent its ask is open.

use std::collections::BTreeMap;

use ahjo_desk_model::{Ask, Copied, GrillAnswer, Mark, Stored, StoredRef, StoredRefused, Verdict};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Store the user's own answer to an open ask without sending it, in place of the one stored before. No agent is told.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StoredSave {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub id: String,
    /// The round the user was shown. An older round than the ask's current one is refused.
    pub round: i64,
    /// The stored answer the user was shown, by its `change`; left out, none. Another one is not overwritten.
    #[serde(default, skip_serializing_if = "crate::is_zero")]
    pub stored: i64,
    pub verdict: Verdict,
    /// The names of the options picked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
    /// To a grilling round: each question's answer, by its id.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub answers: BTreeMap<String, GrillAnswer>,
    /// Files sent to [`crate::ATTACHED_PATH`] first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Copied>,
    /// All the marks that go with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<Mark>,
}

/// List the answers the user has stored on a desk and not sent, the first stored first.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct StoredList {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    /// Also the sessions that asked on this desk, for who cannot see which ones run.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub askers: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StoredListed {
    pub stored: Vec<Stored>,
    /// Higher after each change to a stored answer: of two lists, the one with the higher number is newer.
    pub change: i64,
    /// The last to ask first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub askers: Vec<String>,
}

/// Send stored answers, each to the agent that asked, its issue and the brain, as an answer sent at once goes. One that cannot be sent stays stored, and the others go. One sent before is not sent again.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StoredSend {
    /// Of any desks of this server.
    pub asks: Vec<StoredRef>,
    /// As an answer's `via`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// Tell each session that asked, as an answer's `to_tell`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub to_tell: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct StoredSent {
    pub sent: Vec<SentAnswer>,
    pub refused: Vec<StoredRefused>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct SentAnswer {
    /// The desk's key.
    pub desk: String,
    pub ask: Ask,
}

/// Drop stored answers without sending them. One stored again since it was shown stays.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StoredDrop {
    pub asks: Vec<StoredRef>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct StoredDropped {}

/// Tell one session of stored answers, as thinking and not as decisions. Refused, with why, when it was not told. The answers stay stored.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StoredDiscuss {
    /// Of any desks of this server.
    pub asks: Vec<StoredRef>,
    /// The session's name.
    pub session: String,
    /// When the session was created, as Ahjo Swarm lists it: another one of its name is not told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created: Option<i64>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}
