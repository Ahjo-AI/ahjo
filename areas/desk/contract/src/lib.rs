//! The desk area's wire types. An agent puts an ask to the user, the user
//! answers and marks it, and the agent reads what was said. What an ask is,
//! and how it reads in words, is `engine/desk-model`, handed on from here.
//!
//! Every command names its desk by key (`desk`); a server with one desk
//! needs none named. Its refusals' codes: `bad_ask` (the ask or answer is
//! not well formed), `not_yet` (a kind this version does not take), `bad_id`,
//! `unknown_ask`, `unknown_desk`, `which_desk`, `old_round` (the ask has a
//! newer round, which the message names), `ask_changed` (the same for its
//! change number), `no_check` (what an ask is checked
//! against does not read) and `store_failed`.

use std::collections::BTreeMap;
use std::time::Duration;

pub use ahjo_desk_model::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Say which desk a command means, and whose it is.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DeskFind {
    /// A desk's key. Left out, the desk is the one `folder` belongs to, else the only one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    /// A folder of the machine the server runs on.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DeskFound {
    pub desk: String,
    /// What the user is called.
    pub user: String,
}

/// Put an ask to the user, or a new round of one. Answers once it is recorded.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct AskCreate {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    /// The ask this is a new round of.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub round_of: Option<String>,
    pub ask: Draft,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct AskCreated {
    pub ask: Ask,
    /// Where the user sees it.
    pub url: String,
}

/// What to check an ask with before it is posted, by whoever posts it. Refuses an ask that could not be posted. Records nothing.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskCheck {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_of: Option<String>,
    pub ask: Draft,
}

/// Neither, unless the desk's settings ask for it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AskChecks {
    /// Reads the ask's words against the rules in its texts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wording: Option<Reader>,
    /// Looks in its texts for what they already say about the ask.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sources: Option<Reader>,
}

/// The user's coding agent, and what it reads with the ask. It runs where the ask is posted from.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Reader {
    pub agent: Agent,
    /// The agent's own choice when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// How long it may take.
    pub seconds: u64,
    pub texts: Vec<Text>,
    /// Documents that were too much to read with the rest.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub left_out: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Agent {
    Claude,
    Codex,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Text {
    /// Its file.
    pub name: String,
    pub text: String,
}

/// Record the user's own answer to an ask, sent from what the user answers in. An agent never answers for the user.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskAnswer {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub id: String,
    /// The round the user was shown. An older round than the ask's current one is refused.
    pub round: i64,
    /// The change the user was shown: refused when anything happened to the ask since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<i64>,
    pub verdict: Verdict,
    /// The names of the options picked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
    /// To a grilling round: each question's answer, by its id. One left out is skipped.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub answers: BTreeMap<String, GrillAnswer>,
    /// What the user answers in, such as `the command line`. It is shown with the answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

/// Record what the user marked on an ask's pictures and document, all of it: these take the place of the marks there. An agent never marks for the user.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskMark {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub id: String,
    /// The round the user was shown. An older round than the ask's current one is refused.
    pub round: i64,
    /// The change the user was shown: refused when anything happened to the ask since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<i64>,
    pub marks: Vec<Mark>,
}

/// Read one ask with its answer and every earlier round.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskShow {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub id: String,
}

/// Wait until an ask is answered or ends, at most `seconds`, and answer it as it then is: still `open` when the time ran out, so ask again.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskWait {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub id: String,
    /// At most 20, and 20 when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
}

/// The longest one [`AskWait`] waits.
pub const LONGEST_WAIT: Duration = Duration::from_secs(20);

/// List a desk's asks by number, one short line each.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct AskList {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    /// Only asks with this status: open ones wait for the user.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bead: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct AsksListed {
    pub asks: Vec<AskLine>,
}

/// Say something under an ask's current round. Its status stays as it was.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskComment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub id: String,
    /// The round it is about: an older one than the ask's current one is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<i64>,
    pub text: String,
    /// The agent that says it, and never the user's name. Left out only by what the user answers in: the words are then the user's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// The tmux session the agent works in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

/// Tie asks to another tmux session, which is then told of their answers: as when the one that asked is gone. All of them, or none.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskTake {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub ids: Vec<String>,
    pub session: String,
    /// What finds that session after it is renamed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmux: Option<Tmux>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct AsksTaken {
    pub asks: Vec<AskLine>,
}

/// List the asks that changed since a reader last marked what it had seen, the latest change last. Marks nothing: do that with inbox_mark_seen once they are read.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InboxList {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    /// Any name; each has its own place.
    pub reader: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct InboxListed {
    pub asks: Vec<AskLine>,
    /// The change they are read up to.
    pub upto: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct InboxSeen {}

/// Mark what a reader has read, so that its inbox lists only later changes. Never moves it back.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InboxMarkSeen {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub reader: String,
    /// What the list it read said it was read up to.
    pub upto: i64,
}

/// End an ask: close it once its answer is acted on, or withdraw it when the question no longer stands.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskEnd {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub id: String,
    pub how: End,
    /// The round it is about: an older one than the ask's current one is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<i64>,
    /// Why the user drops it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum End {
    Close,
    Withdraw,
    /// The user's alone: sets an open ask aside, and no session is told.
    Drop,
}

ahjo_core::typed_commands! {
    names NAMES;
    DeskFind => "desk_find", DeskFound;
    AskCheck => "ask_check", AskChecks;
    AskCreate => "ask_create", AskCreated;
    AskAnswer => "ask_answer", Ask;
    AskMark => "ask_mark", Ask;
    AskShow => "ask_show", Ask;
    AskWait => "ask_wait", Ask, timeout LONGEST_WAIT.saturating_add(Duration::from_secs(10));
    AskList => "ask_list", AsksListed;
    AskComment => "ask_comment", Ask;
    AskTake => "ask_take", AsksTaken;
    AskEnd => "ask_end", Ask;
    InboxList => "inbox_list", InboxListed;
    InboxMarkSeen => "inbox_mark_seen", InboxSeen;
}
