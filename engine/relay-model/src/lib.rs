//! A relay's data as it crosses the wire: the relay definition and its
//! nodes, its layout and comments, authoring requests and results, run
//! requests, a run's public projection, attempts and escalations, and
//! validation findings. It is plain data, so an area's contract may use it
//! (ARCHITECTURE.md, rule 3); the relay engine reads, writes, validates
//! and runs it.

mod actor;
mod agent;
mod authoring;
mod branches;
mod cards;
mod comments;
mod examples;
mod finding;
pub mod flow;
mod harness_choices;
mod layout;
mod relay;
mod run;
mod run_attempts;
mod run_conversation;
mod run_evidence;
mod run_gates;
mod run_projection;
mod run_timeline;
mod seat_brief;
mod sessions;
mod vocabulary;

pub use actor::{USER, actor_from, is_user, valid_actor};
pub use agent::{
    SAVED_AGENT_SCHEMA, SavedAgent, SavedAgentUsage, SavedAgentUse, TrackRecordEntry,
    UnreadableSavedAgent,
};
pub use authoring::{
    CommentPatch, CommentsEdit, CommentsWritten, DocumentChanges, Edit, EndUpdate, GateUpdate,
    InputCardUpdate, LayoutEdit, LayoutPatch, LimitUpdate, Precondition, RelayChange,
    RelayDeletion, RestoredCard,
};
pub use branches::{kept_branch, run_branch, run_tag};
pub use cards::{
    Brief, COMMAND_TIMEOUT_DEFAULT, COMMAND_TIMEOUT_MAX, END_IN, End, GATE_FAIL, GATE_IN,
    GATE_JUDGE, GATE_PASS, Gate, HARNESS_DEFAULT_MODEL, INPUT_CARD_OUT, InputCard, Limit, Port,
    RelayInput, RelayOutput, Seat, SeatSettings, Step, Wire,
};
pub use comments::{
    COMMENTS_SCHEMA, Comment, Comments, MAX_REPLY_BYTES, ON_RELAY, Reply, anchor_card,
};
pub use examples::{EXAMPLES, Example, example};
pub use finding::{Code, Finding, Report};
pub use harness_choices::{EffortPolicy, HarnessChoices, HarnessModel};
pub use layout::{LAYOUT_SCHEMA, Layout, LayoutCard, LayoutWire};
pub use relay::{RELAY_SCHEMA, Relay, RelayArchive, RelayListing};
pub use run::{
    ResumeMode, ResumeRequest, RunInput, RunOutput, RunSessionSummary, RunStart, RunSummary,
    UserPick, UserVerdict,
};
pub use run_attempts::{
    AttemptCommand, AttemptInput, AttemptOutput, AttemptPick, AttemptSeat, AttemptTokens,
    AttemptVerdict, CommandStop, EvidenceItem, EvidenceText, ModelTokens, RunAttempts, StepAttempt,
    StepAttempts, StepPort,
};
pub use run_conversation::{Action, Said, SeatConversation, Speaker};
pub use run_evidence::{RunArtifact, RunBrief, RunEvidence, RunProblem, WrittenFile};
pub use run_gates::{
    DecisionInput, DecisionLimit, DecisionRoute, DecisionTarget, DecisionTargetKind, GateDecision,
    GateState, RunGate,
};
pub use run_projection::{
    DeskAsk, Escalation, GateInput, GateRequest, PublicEvent, PublicInputRef, PublicOrigin,
    RunProjection, RunSendBack, WaitingGate, plain_reason,
};
pub use run_timeline::{
    MarkKind, NamedPaths, RunTimeline, SpanEnd, SpanKind, TimelineMark, TimelineSpan, TurnWait,
    TurnWaitKind, named_paths,
};
pub use seat_brief::{BriefPart, Part, brief_parts};
pub use sessions::valid_prefix;
pub use vocabulary::{
    CommentKind, Effort, EndOutcome, Formation, GateKind, Harness, PortKind, UserChannel, WhenSpent,
};
