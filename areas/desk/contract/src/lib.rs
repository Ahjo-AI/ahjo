//! The desk area's wire types. An agent puts an ask to the user, the user
//! answers, and the agent reads the answer.
//!
//! Every command names its desk by key (`desk`); a server with one desk
//! needs none named. Its refusals' codes: `bad_ask` (the ask or answer is
//! not well formed), `not_yet` (a kind this version does not take), `bad_id`,
//! `unknown_ask`, `unknown_desk`, `which_desk`, `old_round` (the ask has a
//! newer round, which the message names), `no_check` (what an ask is checked
//! against does not read) and `store_failed`.

use std::time::Duration;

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
    /// The ask this is a new round of. The round takes from the one before it: bead, kind, project, asked_by and session, where they are left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub round_of: Option<String>,
    /// The Bead the ask is about: required for a new ask.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bead: Option<String>,
    /// look, decide or do; look when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// Required.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The title when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub question: Option<String>,
    /// What the asker recommends, and why.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recommend: Option<String>,
    /// The desk's name when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asked_by: Option<String>,
    /// The tmux session to tell of the answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// What finds that session after it is renamed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tmux: Option<Tmux>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<OptionDraft>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct OptionDraft {
    /// Required, and unlike the others'.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Tmux {
    pub socket: String,
    pub id: String,
    pub created: i64,
    pub pane: String,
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
    pub ask: AskCreate,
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
    pub verdict: Verdict,
    /// The names of the options picked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
    /// What the user answers in, such as `the command line`. It is shown with the answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub enum Verdict {
    #[serde(rename = "accept")]
    Accept,
    /// Needs a comment saying why.
    #[serde(rename = "send back")]
    SendBack,
    /// One or more of the options.
    #[serde(rename = "pick")]
    Pick,
    #[serde(rename = "acknowledge")]
    Acknowledge,
    #[serde(rename = "reject")]
    Reject,
    /// No verdict: the comment is the answer.
    #[serde(rename = "marks")]
    Marks,
    /// Given in the agent's session or by voice.
    #[serde(rename = "elsewhere")]
    Elsewhere,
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

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct AskLine {
    pub id: String,
    pub kind: String,
    pub bead: String,
    pub status: Status,
    pub round: i64,
    /// The answer in a few words, else the title.
    pub says: String,
    pub revision: i64,
    pub updated_at: String,
}

/// End an ask: close it once its answer is acted on, or withdraw it when the question no longer stands.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskEnd {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub id: String,
    pub how: End,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum End {
    Close,
    Withdraw,
    /// The user's alone: sets an open ask aside, and no session is told.
    Drop,
}

/// An ask at its current round, with the rounds before.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Ask {
    pub id: String,
    pub bead: String,
    #[serde(flatten)]
    pub now: Round,
    /// The desk's change number when anything last happened to the ask.
    pub revision: i64,
    /// Its line in a list: the answer in a few words, else the title.
    pub says: String,
    /// The earlier rounds, oldest first.
    pub history: Vec<Round>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Round {
    pub round: i64,
    pub kind: String,
    pub status: Status,
    pub title: String,
    pub question: String,
    pub recommend: String,
    pub project: String,
    pub asked_by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmux: Option<Tmux>,
    pub options: Vec<Choice>,
    pub answer: Option<Answer>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Open,
    Answered,
    Closed,
    Withdrawn,
    Dropped,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Choice {
    pub name: String,
    pub why: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Answer {
    /// Who gave it.
    pub by: String,
    /// What it was given in, as that said of itself: no proof of who typed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    pub verdict: Verdict,
    pub options: Vec<String>,
    pub comment: String,
    pub at: String,
    /// The whole answer in words.
    pub words: String,
}

ahjo_core::typed_commands! {
    names NAMES;
    DeskFind => "desk_find", DeskFound;
    AskCheck => "ask_check", AskChecks;
    AskCreate => "ask_create", AskCreated;
    AskAnswer => "ask_answer", Ask;
    AskShow => "ask_show", Ask;
    AskWait => "ask_wait", Ask, timeout LONGEST_WAIT.saturating_add(Duration::from_secs(10));
    AskList => "ask_list", AsksListed;
    AskEnd => "ask_end", Ask;
}
