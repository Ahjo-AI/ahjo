//! Ahjo's relay engine. This crate holds the state directory that stores
//! relays, comments, layouts, agents, the validation that
//! names what stops a run, and the runs. The data it reads, writes and
//! answers with is `ahjo-relay-model`'s.
//!
//! Relay definitions and run state use Ahjo's schema and validation codes.

mod agents;
mod agents_migration;
mod arrange;
mod attempt_limits;
mod authoring;
mod authoring_controls;
mod authoring_create;
mod authoring_delete;
mod authoring_input;
mod authoring_judge;
mod authoring_port;
mod authoring_restore;
mod authoring_staff;
mod authoring_type;
mod authoring_wire;
mod code_binding;
mod code_check;
mod command_step;
mod comments_authoring;
mod contract_names;
mod contract_outputs;
mod contract_verdict;
mod conversation_story;
mod coordinator;
mod desk_end;
mod document_migrate;
mod error;
mod examples;
mod executor;
mod fault;
mod folder_skip;
mod folder_snapshot;
mod gate_replay;
mod gate_views;
mod graph;
mod harness;
mod kept_copy;
mod layout_authoring;
mod layout_placement;
mod ledger;
mod ledger_migrate;
mod limits;
mod links;
mod notifications;
mod old_user_gates;
mod output_refs;
pub mod outputs;
mod port_delivery;
mod quota;
mod relay_archives;
mod relay_documents;
mod relay_history;
mod run_admission;
mod run_attempts;
mod run_bindings;
mod run_capture;
mod run_conversation;
mod turn_waits;
pub use run_conversation::Here;
mod run_delete;
mod run_dispatch;
mod run_escalation;
mod run_evidence;
mod run_folder;
mod run_gate;
mod run_inputs;
mod run_job;
mod run_judges;
mod run_left_seats;
mod run_limit;
mod run_open_dispatch;
mod run_pick;
mod run_projection;
mod run_reattach;
mod run_recovery;
mod run_replay;
mod run_rerun;
mod run_resume;
mod run_scheduler;
mod run_shutdown;
mod run_storage;
mod run_timeline;
mod run_timer;
mod run_wait;
mod run_worker;
mod run_workspace;
mod run_workspace_recovery;
mod run_written;
mod seats;
mod state_upgrade;
mod store;
mod stored_upgrade;
mod turn_worktrees;
mod unopened;
mod validate;

mod workspaces;
mod write;

pub use agents::{SavedAgentEdit, SavedAgentStore, check_agent_id};
pub use ahjo_core::Error;
pub use arrange::arrange;
pub use attempt_limits::{AttemptLimits, TokenMeter};
pub use code_binding::CodeGateBinding;
pub use code_check::{CodeGateEvaluator, GateEvaluator, evaluate_code_check};
pub use contract_outputs::{OutputPayload, parse_outputs};
pub use contract_verdict::{JudgeVerdict, parse_verdict};
pub use coordinator::{AdmissionFailure, Coordinator, OnBlock, RunSettings, RunsHeld};
pub use executor::{
    ExecutionEvent, ExecutionSink, Executor, JudgeCorrection, LabExecutor, LeftSeat, OpenDispatch,
    StepExecution, StepResult, UnavailableExecutor, seat_session_name,
};
pub use harness::{
    Antigravity, Claude, Codex, Freehand, Grok, HarnessAdapter, Harnesses, Keys, Launch, Pi,
    Pointer, SeatBinding, Shell, TokenUsage, TranscriptRoots, Turn, TurnState, codex_threads,
    harness_id, harness_word,
};
pub use kept_copy::{Budget, KeptCopy};
pub use layout_placement::free_layout_position;
pub use ledger::{LEDGER_SCHEMA, Ledger, RunEvent, validate as validate_ledger};
pub use limits::{LimitUse, LimitWarning};
pub use notifications::{resume_commands, shell_word};
pub use port_delivery::{GateEvidence, GateFeedback, GateReason, RoutedInput, merge_port_inputs};
pub use relay_documents::AppliedDocument;
pub use run_admission::run_admission;
pub use run_bindings::{BindingsSnapshot, RunBinding};
pub use run_dispatch::{CompletionSentinel, parse_completion_sentinel};
pub use run_escalation::{EscalationSentinel, parse_escalation, project_escalations};
pub use run_inputs::{
    ISSUE_REFERENCE, input_findings, issue_placeholder, placed_run_inputs, relay_run_inputs,
    render_run_inputs, resolve_run_inputs, substitute_run_inputs, unrepeat_placed,
};
pub use run_projection::project_run;
pub use run_wait::{RunWait, WaitUntil};
pub use seats::{
    AgentSeat, Dispatch, DispatchId, DispatchResult, LocalSeats, SEAT_ASKS, SEAT_UNSENT, SeatEvent,
    SeatExecutor, SeatFuture, SeatId, SeatRecords, SeatSide, SeatWait, Submission,
    SubmissionAction, TurnWatch, stage_pointer,
};
pub use store::Store;
pub use stored_upgrade::NotUpgraded;
pub use turn_worktrees::{PublishedTurn, TurnWorkspace, TurnWorktrees};
pub use validate::validate;
pub use workspaces::{Workspaces, Worktree};

/// Who acted when a request names no one: Ahjo itself, as Archon's
/// `agent:archon` named Archon.
pub const DEFAULT_ACTOR: &str = "agent:ahjo";
