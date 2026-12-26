//! Authoring requests and results: one edit of a relay, its layout or its
//! comments, the precondition it is checked against, and what it answers.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};

use crate::{
    Comments, Effort, End, EndOutcome, Formation, Gate, GateKind, Harness, InputCard, Layout,
    LayoutCard, LayoutWire, Limit, PortKind, Relay, RelayInput, RelayOutput, Step, WhenSpent,
};

#[derive(Clone, Debug, Default)]
pub struct Precondition {
    pub rev: i64,
    pub etag: String,
}

#[derive(Clone, Debug)]
pub struct Edit {
    pub relay: Relay,
    pub etag: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
pub struct DocumentChanges {
    pub added: Vec<String>,
    pub removed: Vec<String>,
    pub changed: Vec<String>,
}

/// A single board mutation, shared by the engine and the relays contract.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(
    rename_all = "snake_case",
    rename_all_fields = "snake_case",
    deny_unknown_fields
)]
pub enum RelayChange {
    /// Set the title of the relay.
    Title(String),
    /// Set the relay’s session prefix. Blank uses the relay’s slug.
    Prefix(String),
    /// Add an Input card.
    CreateInputCard {
        /// The card’s title.
        #[serde(default, deserialize_with = "default_on_null")]
        title: String,
        /// What the work should accomplish.
        #[serde(default, deserialize_with = "default_on_null")]
        goal: String,
        /// Reference files as absolute paths.
        #[serde(default, deserialize_with = "default_on_null")]
        files: Vec<String>,
        /// Horizontal board position.
        #[serde(default, deserialize_with = "default_on_null")]
        x: i64,
        /// Vertical board position.
        #[serde(default, deserialize_with = "default_on_null")]
        y: i64,
    },
    /// Change the details or declared inputs and outputs of an Input card.
    UpdateInputCard(InputCardUpdate),
    /// Remove an Input card and its wires.
    DeleteInputCard {
        /// The id of the card or wire.
        #[serde(default, deserialize_with = "default_on_null")]
        id: String,
    },
    /// Add a step with seats for its formation.
    CreateStep {
        /// How the seats work together.
        #[serde(default, deserialize_with = "default_on_null")]
        formation: Formation,
        /// The card’s title.
        #[serde(default, deserialize_with = "default_on_null")]
        title: String,
        /// Horizontal board position.
        #[serde(default, deserialize_with = "default_on_null")]
        x: i64,
        /// Vertical board position.
        #[serde(default, deserialize_with = "default_on_null")]
        y: i64,
    },
    /// Change a step’s title or node.
    UpdateStep {
        /// The id of the card or wire.
        #[serde(default, deserialize_with = "default_on_null")]
        id: String,
        /// The card’s title.
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        /// The node the step runs on. Blank uses the coordinator.
        #[serde(skip_serializing_if = "Option::is_none")]
        node: Option<String>,
    },
    /// Replace a step’s title and brief.
    EditStep {
        /// The id of the card or wire.
        #[serde(default, deserialize_with = "default_on_null")]
        id: String,
        /// The card’s title.
        #[serde(default, deserialize_with = "default_on_null")]
        title: String,
        /// Goal, repository, issue reference, files and links. Null clears the brief.
        #[serde(skip_serializing_if = "Option::is_none")]
        brief: Option<crate::Brief>,
    },
    /// Change how the seats in a step work together.
    SetStepFormation {
        /// The id of the card or wire.
        #[serde(default, deserialize_with = "default_on_null")]
        id: String,
        /// How the seats work together.
        #[serde(default, deserialize_with = "default_on_null")]
        formation: Formation,
        /// The seat to keep when changing the step formation.
        #[serde(default, deserialize_with = "default_on_null")]
        keep_seat_id: String,
        /// Replacement seats for the changed step formation.
        #[serde(
            default,
            deserialize_with = "some",
            skip_serializing_if = "Option::is_none"
        )]
        seats: Option<Vec<crate::Seat>>,
    },
    /// Remove a step, its wires and its Limit cards.
    DeleteStep {
        /// The id of the card or wire.
        #[serde(default, deserialize_with = "default_on_null")]
        id: String,
    },
    /// Set a seat’s agent and harness settings.
    StaffSeat {
        /// The step’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        step_id: String,
        /// The seat’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        seat_id: String,
        /// The id of the saved agent in the seat.
        #[serde(default, deserialize_with = "default_on_null")]
        agent: String,
        /// The harness the seat runs.
        #[serde(default, deserialize_with = "default_on_null")]
        harness: Harness,
        /// Blank inherits the agent model. "default" uses the harness default.
        #[serde(default, deserialize_with = "default_on_null")]
        model: String,
        /// The seat’s reasoning effort.
        #[serde(default, deserialize_with = "default_on_null")]
        effort: Effort,
    },
    /// Swap staffing between two seats.
    SwapSeats {
        /// The source step’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        from_step: String,
        /// The source seat’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        from_seat: String,
        /// The destination step’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        to_step: String,
        /// The destination seat’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        to_seat: String,
    },
    /// Make a seat the lead of its step.
    MakeLead {
        /// The step’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        step_id: String,
        /// The seat’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        seat_id: String,
    },
    /// Replace a step’s brief.
    SetBrief {
        /// The step’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        step_id: String,
        /// What the work should accomplish.
        #[serde(default, deserialize_with = "default_on_null")]
        goal: String,
        /// The repository this step works in.
        #[serde(default, deserialize_with = "default_on_null")]
        repository: String,
        /// The issue reference this step serves.
        #[serde(default, deserialize_with = "default_on_null")]
        issue: String,
        /// Reference files as absolute paths.
        #[serde(default, deserialize_with = "default_on_null")]
        files: Vec<String>,
        /// Reference links for the step.
        #[serde(default, deserialize_with = "default_on_null")]
        links: Vec<String>,
    },
    /// Remove a step’s brief.
    ClearBrief {
        /// The step’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        step_id: String,
    },
    /// Add an input or output port to a step.
    AddPort {
        /// The step’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        step_id: String,
        /// Which side of the step, `input` or `output`.
        #[serde(default, deserialize_with = "default_on_null")]
        direction: String,
        /// The port’s label.
        #[serde(default, deserialize_with = "default_on_null")]
        label: String,
        /// What an output carries. Blank uses text.
        #[serde(default, deserialize_with = "default_on_null")]
        kind: PortKind,
    },
    /// Change a port’s label or kind.
    UpdatePort {
        /// The step’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        step_id: String,
        /// The port’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        port_id: String,
        /// The port’s label.
        #[serde(skip_serializing_if = "Option::is_none")]
        label: Option<String>,
        /// What an output carries. Blank uses text.
        #[serde(skip_serializing_if = "Option::is_none")]
        kind: Option<PortKind>,
    },
    /// Remove a port and its wires.
    RemovePort {
        /// The step’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        step_id: String,
        /// The port’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        port_id: String,
    },
    /// Restore a removed port and its wires.
    RestorePort {
        /// The step’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        step_id: String,
        /// Which side of the step, `input` or `output`.
        #[serde(default, deserialize_with = "default_on_null")]
        direction: String,
        /// The port to restore.
        port: crate::Port,
        /// Where to reinsert the removed item. Omit to append.
        #[serde(
            default,
            deserialize_with = "restore_index",
            skip_serializing_if = "Option::is_none"
        )]
        index: Option<usize>,
        /// Wires to restore with the item.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        wires: Vec<crate::Wire>,
    },
    /// Connect two ports.
    CreateWire {
        /// The source endpoint as `<card-id>:<port-id>`.
        #[serde(default, deserialize_with = "default_on_null")]
        from: String,
        /// The destination endpoint as `<card-id>:<port-id>`.
        #[serde(default, deserialize_with = "default_on_null")]
        to: String,
        /// The id of the card or wire.
        #[serde(default, deserialize_with = "default_on_null")]
        id: String,
        /// Whether to join a wire to an occupied input.
        #[serde(default, deserialize_with = "default_on_null")]
        join_if_occupied: bool,
    },
    /// Disconnect two ports.
    DeleteWire {
        /// The source endpoint as `<card-id>:<port-id>`.
        #[serde(default, deserialize_with = "default_on_null")]
        from: String,
        /// The destination endpoint as `<card-id>:<port-id>`.
        #[serde(default, deserialize_with = "default_on_null")]
        to: String,
    },
    /// Move an existing wire to another input.
    MoveWire {
        /// The source endpoint as `<card-id>:<port-id>`.
        #[serde(default, deserialize_with = "default_on_null")]
        from: String,
        /// The former destination endpoint as `<card-id>:<port-id>`.
        #[serde(default, deserialize_with = "default_on_null")]
        previous_to: String,
        /// The destination endpoint as `<card-id>:<port-id>`.
        #[serde(default, deserialize_with = "default_on_null")]
        to: String,
        /// Whether to join a wire to an occupied input.
        #[serde(default, deserialize_with = "default_on_null")]
        join_if_occupied: bool,
        /// Whether to remove the old input port.
        #[serde(default, deserialize_with = "default_on_null")]
        remove_previous_input: bool,
    },
    /// Add a gate to the board.
    CreateGate {
        /// The card’s title.
        #[serde(default, deserialize_with = "default_on_null")]
        title: String,
        /// Who or what decides. Defaults to `judge` on creation.
        #[serde(default = "judge_gate", deserialize_with = "gate_kinds")]
        #[schemars(schema_with = "new_gate_kinds")]
        kinds: Vec<GateKind>,
        /// What the gate checks.
        #[serde(default, deserialize_with = "default_on_null")]
        criterion: String,
        /// The profile for a code check.
        #[serde(default, deserialize_with = "default_on_null")]
        check: String,
        /// The exact version of the code check.
        #[serde(default, deserialize_with = "default_on_null")]
        check_version: String,
        /// The code check’s parameter.
        #[serde(default, deserialize_with = "default_on_null")]
        check_value: String,
        /// Reference files as absolute paths.
        #[serde(default, deserialize_with = "default_on_null")]
        files: Vec<String>,
        /// Horizontal board position.
        #[serde(default, deserialize_with = "default_on_null")]
        x: i64,
        /// Vertical board position.
        #[serde(default, deserialize_with = "default_on_null")]
        y: i64,
    },
    /// Change a gate’s kinds, criterion or code check.
    UpdateGate(GateUpdate),
    /// Set the chain of steps that judges a gate.
    SetGateJudge {
        /// The gate’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        gate_id: String,
        /// The ids of the judging steps, in order.
        #[serde(default, deserialize_with = "default_on_null")]
        chain: Vec<String>,
    },
    /// Detach a gate’s judge.
    DetachGateJudge {
        /// The gate’s id.
        #[serde(default, deserialize_with = "default_on_null")]
        gate_id: String,
    },
    /// Remove a gate and its wires.
    DeleteGate {
        /// The id of the card or wire.
        #[serde(default, deserialize_with = "default_on_null")]
        id: String,
    },
    /// Add an end card.
    CreateEnd {
        /// The card’s title.
        #[serde(default, deserialize_with = "default_on_null")]
        title: String,
        /// What this path ends with.
        #[serde(default, deserialize_with = "default_on_null")]
        outcome: EndOutcome,
        /// Horizontal board position.
        #[serde(default, deserialize_with = "default_on_null")]
        x: i64,
        /// Vertical board position.
        #[serde(default, deserialize_with = "default_on_null")]
        y: i64,
    },
    /// Change an end card’s title or outcome.
    UpdateEnd(EndUpdate),
    /// Remove an end card and its wires.
    DeleteEnd {
        /// The id of the card or wire.
        #[serde(default, deserialize_with = "default_on_null")]
        id: String,
    },
    /// Cap a step or relay.
    CreateLimit {
        /// The card’s title.
        #[serde(default, deserialize_with = "default_on_null")]
        title: String,
        /// The id of the step or Input card the limit covers.
        #[serde(default, deserialize_with = "default_on_null")]
        scope: String,
        /// The attempt cap.
        #[serde(skip_serializing_if = "Option::is_none")]
        attempts: Option<i64>,
        /// The time cap in seconds.
        #[serde(skip_serializing_if = "Option::is_none")]
        seconds: Option<i64>,
        /// When to warn before time runs out, in seconds.
        #[serde(skip_serializing_if = "Option::is_none")]
        warn_seconds: Option<i64>,
        /// The token cap.
        #[serde(skip_serializing_if = "Option::is_none")]
        tokens: Option<i64>,
        /// What to do at the cap: `fail` (also when blank) or `best`.
        /// `stop`, waiting for the user, is only read from older relays and runs.
        #[serde(default, deserialize_with = "default_on_null")]
        when_spent: WhenSpent,
        /// Horizontal board position.
        #[serde(default, deserialize_with = "default_on_null")]
        x: i64,
        /// Vertical board position.
        #[serde(default, deserialize_with = "default_on_null")]
        y: i64,
    },
    /// Change the scope or caps of a Limit card.
    UpdateLimit(LimitUpdate),
    /// Remove a Limit card.
    DeleteLimit {
        /// The id of the card or wire.
        #[serde(default, deserialize_with = "default_on_null")]
        id: String,
    },
    /// Restore exactly one removed card and its wires.
    RestoreCard {
        /// The card to restore.
        #[serde(flatten)]
        card: RestoredCard,
        /// Wires to restore with the item.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        wires: Vec<crate::Wire>,
        /// Where to reinsert the removed item. Omit to append.
        #[serde(
            default,
            deserialize_with = "restore_index",
            skip_serializing_if = "Option::is_none"
        )]
        index: Option<usize>,
        /// Horizontal board position.
        #[serde(default, deserialize_with = "default_on_null")]
        x: i64,
        /// Vertical board position.
        #[serde(default, deserialize_with = "default_on_null")]
        y: i64,
    },
}

fn default_on_null<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(
    deserializer: D,
) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

fn some<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

fn judge_gate() -> Vec<GateKind> {
    vec![GateKind::Judge]
}

/// The kinds an edit may give a gate: never the user, whom only older relays
/// have on one.
fn new_gate_kinds(_: &mut schemars::SchemaGenerator) -> schemars::Schema {
    schemars::json_schema!({
        "type": "array",
        "items": { "type": "string", "enum": [GateKind::Code, GateKind::Judge] }
    })
}

fn gate_kinds<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<GateKind>, D::Error> {
    let kinds: Vec<GateKind> = default_on_null(deserializer)?;
    Ok(if kinds.is_empty() {
        judge_gate()
    } else {
        kinds
    })
}

fn restore_index<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<usize>, D::Error> {
    Ok(Option::<i64>::deserialize(deserializer)?.and_then(|index| index.try_into().ok()))
}

/// An archived relay and the id shared by its archived layout.
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct RelayDeletion {
    pub id: String,
    pub slug: String,
    pub title: String,
    pub archive_id: String,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(default, rename_all = "snake_case", deny_unknown_fields)]
pub struct EndUpdate {
    /// The card’s id.
    #[serde(deserialize_with = "default_on_null")]
    pub id: String,
    /// The card’s title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// What this path ends with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<EndOutcome>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(default, rename_all = "snake_case", deny_unknown_fields)]
pub struct LimitUpdate {
    /// The card’s id.
    #[serde(deserialize_with = "default_on_null")]
    pub id: String,
    /// The card’s title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The id of the step or Input card the limit covers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    /// The attempt cap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempts: Option<i64>,
    /// The time cap in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<i64>,
    /// When to warn before time runs out, in seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warn_seconds: Option<i64>,
    /// The token cap.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<i64>,
    /// What to do at the cap: `fail` (also when blank) or `best`.
    /// `stop`, waiting for the user, is only read from older relays and runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when_spent: Option<WhenSpent>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(default, rename_all = "snake_case", deny_unknown_fields)]
pub struct GateUpdate {
    /// The card’s id.
    #[serde(deserialize_with = "default_on_null")]
    pub id: String,
    /// The card’s title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Who or what decides. Defaults to `judge` on creation.
    #[serde(deserialize_with = "some", skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "new_gate_kinds")]
    pub kinds: Option<Vec<GateKind>>,
    /// What the gate checks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub criterion: Option<String>,
    /// The profile for a code check.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check: Option<String>,
    /// The exact version of the code check.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_version: Option<String>,
    /// The code check’s parameter.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub check_value: Option<String>,
    /// Reference files as absolute paths.
    #[serde(deserialize_with = "some", skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(default, rename_all = "snake_case", deny_unknown_fields)]
pub struct InputCardUpdate {
    /// The card’s id.
    #[serde(deserialize_with = "default_on_null")]
    pub id: String,
    /// The card’s title.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// What the work should accomplish.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    /// Reference files as absolute paths.
    #[serde(deserialize_with = "some", skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<String>>,
    /// What to include in the run brief.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_hint: Option<String>,
    /// Inputs declared by the card.
    #[serde(deserialize_with = "some", skip_serializing_if = "Option::is_none")]
    pub inputs: Option<Vec<RelayInput>>,
    /// Outputs declared by the card.
    #[serde(deserialize_with = "some", skip_serializing_if = "Option::is_none")]
    pub outputs: Option<Vec<RelayOutput>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case", try_from = "RestoredCards")]
pub enum RestoredCard {
    InputCard(InputCard),
    Step(Step),
    Gate(Gate),
    End(End),
    Limit(Limit),
}

// The legacy restore operation allows null placeholders for the other card kinds.
#[derive(Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
struct RestoredCards {
    input_card: Option<InputCard>,
    step: Option<Step>,
    gate: Option<Gate>,
    end: Option<End>,
    limit: Option<Limit>,
}

impl TryFrom<RestoredCards> for RestoredCard {
    type Error = &'static str;

    fn try_from(cards: RestoredCards) -> Result<Self, Self::Error> {
        let mut nodes = [
            cards.input_card.map(Self::InputCard),
            cards.step.map(Self::Step),
            cards.gate.map(Self::Gate),
            cards.end.map(Self::End),
            cards.limit.map(Self::Limit),
        ]
        .into_iter()
        .flatten();
        match (nodes.next(), nodes.next()) {
            (Some(node), None) => Ok(node),
            _ => Err("restore_card requires exactly one card"),
        }
    }
}

#[derive(Clone, Debug)]
pub enum LayoutPatch {
    /// Places chosen by hand: the layout is kept as placed.
    Cards(Vec<LayoutCard>),
    /// Arrange's own places: the board may lay its cards out again.
    Arranged(Vec<LayoutCard>),
    Wires(Vec<LayoutWire>),
}

#[derive(Clone, Debug)]
pub struct LayoutEdit {
    pub layout: Layout,
    pub etag: String,
}

#[derive(Clone, Debug)]
pub enum CommentPatch {
    /// A new comment or annotation on `on`, saying `text`.
    Add {
        kind: crate::CommentKind,
        on: String,
        by: String,
        text: String,
    },
    /// A reply to a comment; `resolves` says it resolves the comment.
    Reply {
        comment_id: String,
        by: String,
        text: String,
        resolves: bool,
    },
    /// Change one's own reply.
    Edit {
        comment_id: String,
        reply_id: String,
        by: String,
        text: String,
    },
    /// Remove one's own reply; a comment left with no replies goes too.
    Delete {
        comment_id: String,
        reply_id: String,
        by: String,
    },
}

/// What a comment patch wrote, with the comments as they now are.
#[derive(Clone, Debug)]
pub struct CommentsWritten {
    pub edit: CommentsEdit,
    /// The comment written to, gone after a delete took its last reply.
    pub comment_id: String,
    /// The reply written or changed; none when one was removed.
    pub reply_id: Option<String>,
}

#[derive(Clone, Debug)]
pub struct CommentsEdit {
    pub comments: Comments,
    pub etag: String,
}
