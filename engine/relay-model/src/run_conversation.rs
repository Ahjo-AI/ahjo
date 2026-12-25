//! What one seat's agent did in one attempt, read from its harness's own
//! conversation: its words, each with the actions it took under them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct SeatConversation {
    pub run_id: String,
    pub step_id: String,
    pub seat_id: String,
    /// The attempt read: the one asked for, or the seat's last.
    pub attempt: i64,
    /// Every attempt the seat sat in, oldest first.
    pub attempts: Vec<i64>,
    pub harness: String,
    /// The node the seat ran on, where its conversation's files are.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub node: String,
    /// The conversation's own files on that node, as the harness wrote
    /// them, oldest first: the raw conversation.
    pub files: Vec<String>,
    /// Why some or all of it cannot be told: the agent never took its
    /// brief, the seat ran on another node, or the harness no longer keeps
    /// a file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub missing: String,
    /// What was said in the attempt, in order.
    pub said: Vec<Said>,
    /// The conversation was longer than one answer carries; the rest is in
    /// its files.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub truncated: bool,
    /// Lines of the files that were not understood and are left out: a
    /// harness writing a shape Ahjo does not know yet.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub skipped: u32,
}

/// Who said something.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Speaker {
    #[default]
    Agent,
    /// What was typed to the agent: its brief's pointer, a reminder, the
    /// user's words.
    User,
}

/// One thing said, by the agent or to it, with the actions the agent took
/// after it, before it said more.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Said {
    /// Unix ms.
    pub at_ms: u64,
    pub by: Speaker,
    /// Empty with actions: the agent acted before it said anything.
    pub text: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<Action>,
}

/// One tool the agent used, summed up: the tool and what it acted on, such
/// as `Edit` `src/x.rs` or `Bash` `cargo test`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct Action {
    /// Unix ms, when it started.
    pub at_ms: u64,
    pub tool: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub target: String,
    /// The file it read or changed, in full, on the seat's node.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub path: String,
    /// The change it made to that file, as diff lines (`-` removed, `+`
    /// added, `@@` where), when it made one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub diff: String,
    /// How long it took, summed over its repeats, when the conversation
    /// says.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub took_ms: u64,
    /// Of that, how long it waited for heavy or Ahjo Host to give it room,
    /// as the line either prints in its output says.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub queued_ms: u64,
    /// It ended in an error (a tool's error, or a command's exit code).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub failed: bool,
    /// The same action taken this many times in a row.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub times: u32,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}
fn is_zero_u32(n: &u32) -> bool {
    *n == 0
}
fn one() -> u32 {
    1
}
fn is_one(n: &u32) -> bool {
    *n == 1
}
