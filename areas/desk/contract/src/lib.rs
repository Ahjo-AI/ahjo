//! The desk area's wire types. An agent puts an ask to the user, the user
//! answers and marks it, and the agent reads what was said. What an ask is,
//! and how it reads in words, is `engine/desk-model`, handed on from here.
//!
//! Every command names its desk by key (`desk`); a server with one desk
//! needs none named. Its refusals' codes: `bad_ask` (the ask or answer is
//! not well formed), `bad_id`,
//! `unknown_ask`, `unknown_desk`, `which_desk`, `old_round` (the ask has a
//! newer round, which the message names), `ask_changed` (the same for its
//! change number), `not_drawn` (a marked picture could not
//! be kept), `stored_changed` (a stored answer is no longer the one the user
//! was shown), `no_check` (what an ask is checked against does not read) and `store_failed`.

use std::collections::BTreeMap;
use std::pin::Pin;
use std::time::Duration;

mod stored;
mod world;

use std::path::PathBuf;

use ahjo_core::Error;
pub use ahjo_core::TypedCommand;
pub use ahjo_desk_model::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
pub use stored::{
    DiscussionDrop, DiscussionDropped, DiscussionTake, DiscussionTaken, SentAnswer, StoredDiscuss,
    StoredDiscussed, StoredDrop, StoredDropped, StoredList, StoredListed, StoredSave, StoredSend,
    StoredSent,
};
pub use world::{LOOPS, PLACES, World};

/// What the desk area gives the other areas of a node whose connectors have
/// the Desk's tools (a provided interface).
pub trait DeskFolders: Send + Sync {
    /// The folders the Desk servers of this machine keep their files in.
    /// Chats reach the Desk by its tools alone, never by these.
    fn folders(&self) -> Vec<PathBuf>;
}

/// What waits for the user on the Desk, for the areas of a node whose
/// connectors have the Desk's tools (a provided interface).
pub trait DeskWaiting: Send + Sync {
    /// The open asks, newest first, as `ask_list` gives them to agents.
    fn waiting(&self) -> Pin<Box<dyn Future<Output = Result<Waiting, Error>> + Send + '_>>;
}

/// The open asks of every desk, as many as one list gives.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Waiting {
    pub asks: Vec<WaitingAsk>,
    /// How many wait, with those past the list's limit.
    pub total: usize,
}

/// One open ask, by what a list says of it.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct WaitingAsk {
    pub id: String,
    /// Its desk's name.
    pub desk: String,
    /// `completion` for a notice of how work came out, else a question.
    pub kind: String,
    pub title: String,
    pub updated_at: String,
}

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

/// List the desks of this server: one for each project that has one.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DeskList {
    /// This one alone, also when it is kept off the list.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DesksListed {
    pub desks: Vec<DeskLine>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DeskLine {
    pub key: String,
    /// What the user calls it.
    pub name: String,
    /// What its asks' ids start with.
    pub prefix: String,
    /// Its project's folder, on the machine the server runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub world: Option<World>,
}

/// Find asks by the words in them: what was asked, answered, marked, said under them or written in their documents, in any round.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskSearch {
    /// Left out, every listed desk is searched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    /// An ask is found when it holds each of these words, in any case.
    pub words: String,
    /// The most to give, 20 when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AsksFound {
    /// The last changed first.
    pub asks: Vec<AskFound>,
    /// How many there are, with those past the limit.
    pub total: usize,
}

/// Draw the user's marks on the pictures of an ask's round that have some, numbered as they are in its words.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskDraw {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub id: String,
    /// The current one when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AskDrawn {
    pub pictures: Vec<DrawnPicture>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DrawnPicture {
    /// The picture's id in the ask.
    pub media: String,
    /// A PNG on the machine the server runs on.
    pub path: String,
}

/// The route a file of an ask is sent to (PUT), under its SHA-256, before the ask is posted.
pub const MEDIA_PATH: &str = "/api/desk/media";

/// The route that shows what an ask showed, from the desk's own copies: `/<desk>/<ask>/<round>/<media>`
/// leads to its first file, with `?small=true` to a small picture of it, and `/<name>` after that is the
/// file of that name.
pub const SHOWN_PATH: &str = "/api/desk/shown";

/// How the names of clips end; any other file is a page or a picture.
pub const CLIPS: [&str; 7] = ["mp4", "m4v", "webm", "mov", "ogv", "mkv", "avi"];

/// The route a file the user attaches to an answer is sent to (POST, its name in `?name=`). It answers
/// with the [`Copied`] to name in the [`AskAnswer`]. `/<desk>/<ask>/<round>/<hash>` after it is one that
/// came with the answer to that round. `/<hash>?name=` is any file sent there, as the app that sent it shows
/// it before the answer goes: a picture by that name is shown, and anything else downloaded.
pub const ATTACHED_PATH: &str = "/api/desk/attached";

/// The route of a world's paintings: `/<desk>/<place>`, a JPEG, the place one of [`PLACES`],
/// or an MP4, one of [`LOOPS`].
pub const PAINTING_PATH: &str = "/api/desk/painting";

/// The most one attached file holds.
pub const LARGEST_ATTACHED: u64 = 25_000_000;

/// Write out the files the user attached to the answer to an ask's round, each under its own name.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AttachmentList {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub id: String,
    /// The current one when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AttachmentsListed {
    pub files: Vec<Attachment>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Attachment {
    pub name: String,
    /// On the machine the server runs on.
    pub path: String,
    /// Where any machine that reaches the desk reads it.
    pub url: String,
}

/// Back up every desk of this server, with the files their asks showed and their answers brought, to a folder on its machine. A folder backed up to before gets only the new files.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DeskBackup {
    /// Its whole path: an empty folder, or one that holds this server's backup. The one in the settings when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DeskBackedUp {
    pub folder: String,
    /// When the records were copied.
    pub at: String,
    /// How many files the backup holds.
    pub files: usize,
    /// How many of them were not in the folder before.
    pub copied: usize,
    /// The files it does not hold, though asks name them.
    pub lacks: Vec<NotBackedUp>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct NotBackedUp {
    pub ask: String,
    pub name: String,
    pub why: String,
}

/// Wait until anything happens to a desk's asks, at most `seconds`, and answer the number of the last change: the one given when nothing did.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DeskWait {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    /// The last change already seen. Left out, it answers at once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<i64>,
    /// Wait for changes to the user's stored answers too: the last one seen, or 0. Only what the user answers in asks for these.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stored: Option<i64>,
    /// The server's start it was seen under. Under another, it answers at once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started: Option<String>,
    /// At most 20, and 20 when left out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DeskChanged {
    pub change: i64,
    /// The last change to stored answers, when that was asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stored: Option<i64>,
    /// Names this start of the server.
    pub started: String,
    /// The build of the browser page this server has. An open page of another one loads itself again.
    pub page: String,
}

/// Show what the agents of a desk's project are doing, from its issues in Beads.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct WorkShow {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    /// Read the issues now. Else what was read in the last five minutes is enough.
    pub fresh: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Work {
    /// How far the epic is that the desk's settings name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slice: Option<Slice>,
    /// The issues in progress, the most important first.
    pub working: Vec<Issue>,
    /// Those closed in the last seven days, the newest first.
    pub done: Vec<Issue>,
}

/// The issues under one epic, counted.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Slice {
    pub id: String,
    pub title: String,
    pub done: usize,
    pub working: usize,
    pub waiting: usize,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Issue {
    pub id: String,
    pub title: String,
    /// Who has it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub assignee: String,
    /// When it was last changed, or closed.
    pub at: String,
}

/// Say which files the desk has no copy of, so that they are sent before an ask that shows them.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MediaCheck {
    /// The SHA-256 of each, in small hexadecimal digits.
    pub hashes: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct MediaMissing {
    pub missing: Vec<String>,
}

/// Say a hands job is done, which starts its project's check of it. Answers at once, with the check running. A job that passes is answered; one that fails stays open with the reasons. Wait for either with ask_wait's `checked`.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskDone {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub id: String,
    /// The round it is about: an older one than the ask's current one is refused.
    pub round: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
    /// Where the user said it, when not on the desk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// As an answer's, once the check passes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub to_tell: bool,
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

fn is_zero(n: &i64) -> bool {
    *n == 0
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
    /// The stored answer the user was shown, by its `change`; left out, none. This one takes its place, and is refused when another is stored.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub stored: i64,
    pub verdict: Verdict,
    /// The names of the options picked.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub comment: String,
    /// To a grilling round: each question's answer, by its id. One left out is skipped.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub answers: BTreeMap<String, GrillAnswer>,
    /// Files sent to [`ATTACHED_PATH`] first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Copied>,
    /// What the user marked, all of it, in place of the marks there: recorded with the answer, or refused with it. Left out, those there stay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub marks: Option<Vec<Mark>>,
    /// What the user answers in, such as `the browser page`. It is shown with the answer, and a Desk app then tells the session that asked. Only the Desk app leaves it out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    /// A Desk app is to tell the session that asked, once it has taken the telling with `untold_take`. So it is with a `via` anyway.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub to_tell: bool,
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

/// Read one ask in words, as an agent is told of it: a round, and what the user answered and marked.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AskRead {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub id: String,
    /// The current one when left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AskText {
    pub text: String,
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
    /// Wait until the check of a hands job has ended, in place of an answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub checked: bool,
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
    /// The desk's last change when they were read: of two lists, the one with the higher number is newer.
    pub change: i64,
    /// What did not arrive at a Bead or the brain, and is no longer tried.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parked: Vec<Undelivered>,
}

/// Read whole every ask of a desk that changed after a change, with its rounds, as an app that keeps them does. All of them when it names no change, or one of before the server last started.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct AskSync {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    /// The last change already read, and the server's start it was read under.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub after: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct AsksSynced {
    pub asks: Vec<Ask>,
    /// The desk's last change when they were read.
    pub change: i64,
    /// Names this start of the server. Another than the one named: these are all the desk's asks, and what was read before may be of other records, as before a restore.
    pub started: String,
}

/// Try again now what has not arrived at a Bead or the brain, also what is no longer tried.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DeliveryRetry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    /// Of these asks; of all when empty.
    pub ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct DeliveriesLeft {
    /// What has still not arrived, with why.
    pub left: Vec<Undelivered>,
}

/// Give up passing on what these asks have not yet told a Bead or the brain. Their records stay as they are.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DeliveryDrop {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct DeliveriesDropped {
    pub dropped: usize,
}

/// Write the brain pages of answered asks anew. The desk does so itself after each answer.
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct PageRewrite {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    /// Of these asks; of all when empty.
    pub ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct PagesRewritten {
    /// The asks that have a page.
    pub ids: Vec<String>,
    /// The pages that are not written yet, with why.
    pub left: Vec<Undelivered>,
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

/// List the asks whose session is still to be told of the user's answer. A Desk app tells it, once it has taken the telling with untold_take.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UntoldList {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct UntoldListed {
    pub asks: Vec<Untold>,
    /// Stored answers that a session is still to be told, to discuss them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub discussions: Vec<Discussion>,
}

/// An ask whose session is still to be told of its answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Untold {
    pub id: String,
    pub round: i64,
    pub session: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmux: Option<Tmux>,
    /// Left out for `free`.
    #[serde(default, skip_serializing_if = "Telling::is_free")]
    pub telling: Telling,
    /// Why an `unsure` one may have arrived, when whoever told it said.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// Of an `unsure` one: what untold_take is given as `again` once the user says to tell it again.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub claim: String,
}

/// What is known of a telling that is not done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Telling {
    /// The session has not heard: whoever can tell it takes it.
    #[default]
    Free,
    /// A Desk app has taken it, a moment ago.
    Held,
    /// The session may have heard: whoever took it is not sure, or never said. Only the user decides to tell it again.
    Unsure,
}

impl Telling {
    fn is_free(&self) -> bool {
        *self == Self::Free
    }
}

/// Take it on to tell an ask's session of its answer, just before doing so. For three minutes nobody else gets it: say what came of it with untold_end by then. Whoever gets no ask tells nobody.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UntoldTake {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub id: String,
    /// The round whose answer it is.
    pub round: i64,
    /// The user said to tell it again, though the session may have heard: the `claim` it had then. An `unsure` one is given only for that, so not once somebody has told it again since.
    // Sent even when there is none: a server from before it forgets what it
    // gives, and has to refuse instead.
    pub again: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct UntoldTaken {
    /// The ask with the answer to tell, as they are now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask: Option<Ask>,
    /// What untold_end is given, beside an ask.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub claim: String,
}

/// Say what came of telling a session, taken with untold_take. It counts after its three minutes too, until somebody takes the telling anew.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UntoldEnd {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub desk: Option<String>,
    pub id: String,
    pub claim: String,
    pub outcome: Outcome,
    /// Why an `unsure` one is, for the user.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    /// The session has it.
    Told,
    /// Nothing of it was typed: it is told once it can be.
    NotSent,
    /// It may have arrived: the user is asked whether to tell it again.
    Unsure,
}

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct UntoldEnded {
    /// Whether the claim still stood.
    pub ended: bool,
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
    DeskList => "desk_list", DesksListed;
    AskCheck => "ask_check", AskChecks, timeout Duration::from_secs(60);
    AskCreate => "ask_create", AskCreated, timeout Duration::from_secs(60);
    AskAnswer => "ask_answer", Ask;
    AskDone => "ask_done", Ask;
    AskDraw => "ask_draw", AskDrawn, timeout Duration::from_secs(120);
    AskMark => "ask_mark", Ask;
    AskShow => "ask_show", Ask;
    AskRead => "ask_read", AskText;
    MediaCheck => "media_check", MediaMissing, timeout Duration::from_secs(120);
    AttachmentList => "attachment_list", AttachmentsListed, timeout Duration::from_secs(60);
    DeskBackup => "desk_backup", DeskBackedUp, timeout Duration::from_secs(6 * 3600);
    DeskWait => "desk_wait", DeskChanged, timeout LONGEST_WAIT.saturating_add(Duration::from_secs(10));
    WorkShow => "work_show", Work, timeout Duration::from_secs(60);
    AskWait => "ask_wait", Ask, timeout LONGEST_WAIT.saturating_add(Duration::from_secs(10));
    AskList => "ask_list", AsksListed;
    AskSync => "ask_sync", AsksSynced, timeout Duration::from_secs(60);
    DeliveryRetry => "delivery_retry", DeliveriesLeft, timeout Duration::from_secs(120);
    DeliveryDrop => "delivery_drop", DeliveriesDropped;
    PageRewrite => "page_rewrite", PagesRewritten, timeout Duration::from_secs(120);
    AskSearch => "ask_search", AsksFound;
    AskComment => "ask_comment", Ask;
    AskTake => "ask_take", AsksTaken;
    AskEnd => "ask_end", Ask;
    UntoldList => "untold_list", UntoldListed;
    UntoldTake => "untold_take", UntoldTaken;
    UntoldEnd => "untold_end", UntoldEnded;
    StoredSave => "stored_save", Stored;
    StoredList => "stored_list", StoredListed;
    StoredSend => "stored_send", StoredSent;
    StoredDrop => "stored_drop", StoredDropped;
    StoredDiscuss => "stored_discuss", StoredDiscussed;
    DiscussionTake => "discussion_take", DiscussionTaken;
    DiscussionDrop => "discussion_drop", DiscussionDropped;
    InboxList => "inbox_list", InboxListed;
    InboxMarkSeen => "inbox_mark_seen", InboxSeen;
}
