//! The relay authoring, layout and start commands shared by the clients.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::document_commands::{AppliedRelay, ApplyRelay, ExportRelay, ExportedRelay};
use crate::{
    EditLayout, End, Finding, Gate, InputCard, Layout, Limit, Relay, RelayArchive, RelayDeletion,
    RelayListing, Step, document::CommentShown, document::CommentsDocument, patch::Changes,
};

/// List the relays on this node.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayList {}

/// List configured repositories for relay runs.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayRepositories {}

/// List relay archives, including partially removed archives.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayArchives {}

/// Permanently remove one relay archive. Run history remains.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayPurge {
    pub slug: String,
    pub archive_id: String,
}

/// Create an empty relay, a rough sketch, or a copy of an example or a relay.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayCreate {
    pub slug: String,
    pub title: Option<String>,
    /// Copy a staffed, wired example from relay list-examples.
    pub example: Option<String>,
    /// Copy this relay with its layout, without its comments and runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy_of: Option<String>,
    /// Rough steps, one per line or separated by semicolons, chained from Input to Done.
    pub steps: Option<String>,
    /// What the relay is for, kept as an annotation on it.
    pub about: Option<String>,
    pub updated_by: Option<String>,
}

/// List the examples a new relay can start from.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayExamples {}

/// Read a relay's intent, steps in run order, staffing, and what stops a run.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayShow {
    pub relay: String,
    /// Read the whole definition with every port and seat id.
    #[serde(default)]
    pub full: bool,
}

/// Say whether a relay can run, with its errors, warnings and next command.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayValidate {
    pub relay: String,
}

/// Apply relay authoring operations in order, saved as one revision. Ids
/// are those `relay show --full` gives.
#[derive(Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayEdit {
    pub relay: String,
    /// The relay revision as last read. A relay changed since is refused.
    pub rev: i64,
    // Described by its own schema, which lists every operation.
    pub changes: Changes,
    /// Who made the change, as the relay's history records it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_by: String,
    pub etag: Option<String>,
}

/// Read every comment and annotation with its replies, oldest first.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayListComments {
    pub relay: String,
}

/// Read every saved revision of a relay, oldest first: what changed, when
/// and by whom.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayHistory {
    pub relay: String,
}

/// The two commands that begin something on a relay take the same fields.
macro_rules! comment_write {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Debug, Deserialize, Serialize, JsonSchema)]
        #[serde(deny_unknown_fields)]
        pub struct $name {
            pub relay: String,
            /// What it says. It may span several lines.
            pub text: String,
            /// A card id or title; a step's seat or port as Step:Seat or
            /// Step:Port; a wire as From->To; the relay when omitted.
            pub on: Option<String>,
            /// Your name, e.g. claude-7 (agent:claude-7).
            pub author: Option<String>,
            pub etag: Option<String>,
        }
    };
}

comment_write! {
    /// Ask for a change on the relay, a card, a seat, a port or a wire. The
    /// comment stays open until someone resolves it.
    RelayComment
}

comment_write! {
    /// Explain the relay, a card, a seat, a port or a wire. An annotation
    /// is never open.
    RelayAnnotate
}

/// Answer a comment or annotation, or change or remove a reply of your own.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayReply {
    pub relay: String,
    /// The comment or annotation, as relay show lists it.
    pub comment_id: String,
    pub text: Option<String>,
    /// A reply of your own: --text changes it, --delete removes it (a
    /// comment left with no replies goes). Needs --author.
    pub reply_id: Option<String>,
    #[serde(default)]
    pub delete: bool,
    /// Your name, e.g. claude-7 (agent:claude-7).
    pub author: Option<String>,
    pub etag: Option<String>,
}

/// Resolve a comment with what you did about it. A later reply opens it
/// again.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayResolve {
    pub relay: String,
    pub comment_id: String,
    pub text: String,
    /// Your name, e.g. claude-7 (agent:claude-7).
    pub author: Option<String>,
    pub etag: Option<String>,
}

/// Read a relay's canvas layout.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayoutShow {
    pub relay: String,
}

/// Change or arrange a relay's canvas layout.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayoutEdit {
    pub relay: String,
    pub change: EditLayout,
    pub etag: Option<String>,
}

/// Arrange the relay board from its flow.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayArrange {
    pub relay: String,
}

/// Archive the definition, layout and comments. Run history remains.
/// Use relay list-archives to see them and relay delete-archive to remove one.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayDelete {
    pub relay: String,
    pub rev: Option<i64>,
    pub etag: Option<String>,
}

/// Start a relay at an Input card or at a particular step.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RelayRun {
    pub relay: String,
    /// Start at this step (id or unique title).
    pub from: Option<String>,
    /// Select an Input card by id or title. Use --inputs for values.
    pub input: Option<String>,
    /// The input values as JSON, e.g. '{"topic":"fog"}'.
    #[serde(default)]
    pub inputs: BTreeMap<String, String>,
    /// Run folder. Each step works in a copy of it in the node's state; the
    /// step's changes, everything it left there, land in the folder when
    /// the step ends, or once a gate passes or picks the attempt, a `.git`
    /// the step made among them. A judge's own files never land. Omit it
    /// for a fresh folder.
    pub cwd: Option<String>,
    pub issue: Option<String>,
    /// A configured repository. The run works in its own branch and worktree.
    pub repository: Option<String>,
    /// The branch the run starts from.
    pub base: Option<String>,
    /// Leave this run's seat sessions and working directories after it ends.
    #[serde(default)]
    pub keep_sessions: bool,
    #[serde(default)]
    pub context_paths: Vec<String>,
    pub actor: Option<String>,
    /// Return the existing run when retrying this start with the same key.
    pub request_id: Option<String>,
    /// Start --from's step again as it started in this earlier run of a
    /// repository: the input its first attempt got, from the commit it
    /// started at, with that run's inputs, issue, repository, base and
    /// context paths. The relay is as it is now, so change a seat, agent,
    /// brief or formation first.
    pub rerun_of: Option<String>,
    pub expected_rev: Option<i64>,
    pub expected_etag: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelaysListed {
    pub node: String,
    pub relays: Vec<RelayListing>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelayRepositoriesListed {
    pub node: String,
    pub repositories: Vec<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelayArchivesListed {
    pub node: String,
    pub archives: Vec<RelayArchive>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelayPurged {
    pub node: String,
    pub removed: RelayArchive,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelayCreated {
    pub node: String,
    pub created: String,
    pub id: String,
    pub title: String,
    pub rev: i64,
    pub steps: Vec<SketchStep>,
    pub next: [String; 2],
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct SketchStep {
    pub id: String,
    pub title: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelayExamplesListed {
    pub node: String,
    pub examples: Vec<RelayExample>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelayExample {
    pub name: String,
    pub title: String,
    pub about: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum RelayShown {
    Full(Box<RelayDefinition>),
    Summary(Box<RelayHandover>),
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelayDefinition {
    pub node: String,
    pub relay: Relay,
    pub etag: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelayHandover {
    pub relay: String,
    pub title: String,
    pub rev: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed: Option<String>,
    /// How many comments are open.
    pub open_comments: usize,
    /// The comments and annotations on the relay itself.
    pub about: Vec<HandoverComment>,
    pub input: Vec<HandoverInput>,
    pub steps: Vec<HandoverStep>,
    pub limits: Vec<HandoverLimit>,
    pub ends: Vec<HandoverEnd>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wires: Vec<HandoverWire>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub removed: Vec<RemovedComment>,
    pub runs: String,
    pub problems: Vec<String>,
    pub next: Vec<String>,
    pub node: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct HandoverComment {
    pub id: String,
    pub kind: crate::CommentKind,
    /// The seat or port of the step it is on, by id; blank when it is on
    /// the card itself.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub part: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub open: bool,
    pub replies: Vec<HandoverReply>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct HandoverReply {
    pub id: String,
    pub author: String,
    pub at: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub resolves: bool,
    pub text: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct HandoverInput {
    pub id: String,
    pub title: String,
    pub next: String,
    pub asks: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gives: Option<String>,
    pub goal: String,
    pub comments: Vec<HandoverComment>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct HandoverStep {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub n: Option<usize>,
    pub id: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unreached: bool,
    #[serde(flatten)]
    pub detail: HandoverStepDetail,
    pub comments: Vec<HandoverComment>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(untagged)]
pub enum HandoverStepDetail {
    Step {
        #[serde(flatten)]
        worker: HandoverWorker,
        #[serde(skip_serializing_if = "Option::is_none")]
        next: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        alongside: Option<String>,
    },
    Gate {
        gate: String,
        decided: String,
        pass: String,
        fail: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        check: Option<String>,
        checks: String,
        judges: Vec<HandoverJudge>,
    },
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct HandoverWorker {
    pub step: String,
    pub who: String,
    pub seats: Vec<HandoverSeat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brief: Option<String>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct HandoverSeat {
    pub id: String,
    pub agent: String,
    pub harness: crate::Harness,
    pub model: String,
    pub effort: crate::Effort,
    /// The tmux session a run gives this seat, `<run>` standing for the
    /// part each run makes its own.
    pub session: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct HandoverJudge {
    pub id: String,
    #[serde(flatten)]
    pub worker: HandoverWorker,
    pub comments: Vec<HandoverComment>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct HandoverLimit {
    pub id: String,
    pub on: String,
    pub caps: String,
    pub then: String,
    pub comments: Vec<HandoverComment>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct HandoverEnd {
    pub id: String,
    pub end: String,
    pub outcome: String,
    pub comments: Vec<HandoverComment>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct HandoverWire {
    pub id: String,
    pub wire: String,
    pub comments: Vec<HandoverComment>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RemovedComment {
    /// The id of what it was on.
    pub on: String,
    #[serde(flatten)]
    pub comment: HandoverComment,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelayValidated {
    pub node: String,
    pub valid: bool,
    pub summary: String,
    pub relay_rev: i64,
    pub relay_etag: String,
    pub errors: Vec<Finding>,
    pub warnings: Vec<Finding>,
    pub next: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelayEdited {
    pub layout: Layout,
    pub layout_etag: String,
    #[serde(flatten)]
    pub definition: RelayDefinition,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub added: Option<AddedCard>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AddedCard {
    InputCard(InputCard),
    Step(Step),
    Gate(Gate),
    End(End),
    Limit(Limit),
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelayCommentsListed {
    pub node: String,
    pub comments: CommentsDocument,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelayHistoryListed {
    pub node: String,
    pub revisions: Vec<Relay>,
}

/// What a comment command wrote, and every comment as it now is.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelayCommentReceipt {
    pub node: String,
    /// The comment written to, as it now is; none when it was removed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<CommentShown>,
    /// The reply written or changed; none when one was removed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_id: Option<String>,
    pub document: CommentsDocument,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct LayoutShown {
    pub node: String,
    pub layout: Layout,
    pub etag: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelayDeleted {
    pub node: String,
    pub deletion: RelayDeletion,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct RelayStarted {
    pub node: String,
    pub run_id: String,
}

ahjo_core::typed_commands! {
    names NAMES;
    RelayList => "relay_list", RelaysListed;
    RelayRepositories => "relay_list_repositories", RelayRepositoriesListed;
    RelayArchives => "relay_list_archives", RelayArchivesListed;
    RelayPurge => "relay_delete_archive", RelayPurged;
    RelayShow => "relay_show", RelayShown;
    RelayValidate => "relay_validate", RelayValidated;
    RelayCreate => "relay_create", RelayCreated;
    RelayExamples => "relay_list_examples", RelayExamplesListed;
    ExportRelay => "relay_export", ExportedRelay;
    ApplyRelay => "relay_apply", AppliedRelay;
    RelayEdit => "relay_edit", RelayEdited;
    RelayListComments => "relay_list_comments", RelayCommentsListed;
    RelayHistory => "relay_list_history", RelayHistoryListed;
    RelayComment => "relay_comment", RelayCommentReceipt;
    RelayAnnotate => "relay_annotate", RelayCommentReceipt;
    RelayReply => "relay_reply", RelayCommentReceipt;
    RelayResolve => "relay_resolve", RelayCommentReceipt;
    LayoutShow => "layout_show", LayoutShown;
    LayoutEdit => "layout_edit", LayoutShown;
    RelayArrange => "relay_arrange", LayoutShown;
    RelayDelete => "relay_delete", RelayDeleted;
    RelayRun => "relay_run", RelayStarted, timeout std::time::Duration::from_secs(60);
}
