//! Answers the user stores without sending, and what becomes of them. Only
//! what the user answers in uses these: no `desk` command and no tool of a
//! chat shows a stored answer, and to every agent its ask is open.

use std::collections::BTreeMap;

use ahjo_desk_model::{
    Ask, Copied, Discussion, GrillAnswer, Mark, Stored, StoredRef, StoredRefused, Verdict,
};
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
    /// A Desk app is to tell each session that asked, once it has taken the telling with `untold_take`. So it is with a `via` anyway.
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

/// Share copies of stored answers with one session, as thinking and not as decisions. Unless the caller tells it, a Desk app does, once it has taken the telling with discussion_take. The answers stay stored.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StoredDiscuss {
    /// Of any desks of this server.
    pub asks: Vec<StoredRef>,
    /// The session's name.
    pub session: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// The caller tells the session itself, and gets what to tell it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tells: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StoredDiscussed {
    pub discussion: Discussion,
    /// The whole message for the session, for a caller that tells it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Take it on to tell a session of a discussion. Only the first who asks is to tell it: whoever gets no text tells nobody.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DiscussionTake {
    pub id: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct DiscussionTaken {
    /// The whole message for the session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

/// Forget a discussion whose session could not be told.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DiscussionDrop {
    pub id: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct DiscussionDropped {}
