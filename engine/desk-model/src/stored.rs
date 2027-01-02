use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Answer, Mark};

/// An answer the user stored on the desk and has not sent. Only what the
/// user answers in shows it: to every agent its ask is as if unanswered.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Stored {
    /// The desk's key.
    pub desk: String,
    /// The ask.
    pub id: String,
    /// The round it answers.
    pub round: i64,
    /// Which storing this is. One stored again has another.
    pub change: i64,
    pub answer: Answer,
    /// All the marks that go with it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub marks: Vec<Mark>,
    /// Why it cannot be sent as it is, such as that the ask has a new round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
}

/// A stored answer as the user was shown it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StoredRef {
    /// The desk's key.
    pub desk: String,
    /// The ask.
    pub id: String,
    pub change: i64,
}

/// A stored answer that was not sent, and stays stored.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct StoredRefused {
    pub desk: String,
    pub id: String,
    pub why: String,
}

/// An answer whose session was not told of it, which the user can have told.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Untold {
    /// The ask.
    pub id: String,
    /// The line that was not told: another answer has another.
    pub line: i64,
    /// The round that was answered.
    pub round: i64,
    /// The session that asked.
    pub session: String,
    /// Why it was not, or may not have been.
    pub why: String,
}
