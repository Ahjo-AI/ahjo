//! The cards of a relay graph and the wires between them.

use serde::{Deserialize, Serialize};

use crate::{
    Effort, EndOutcome, Formation, GateKind, Harness, PortKind, SavedAgent, UserChannel, WhenSpent,
};

/// The relay's entry card (`[[input_card]]`), with its `out` port.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields, rename_all = "snake_case")]
pub struct InputCard {
    pub id: String,
    pub title: String,
    pub goal: String,
    /// Reference files, as absolute paths.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// What a run's brief should hold, when the relay declares no inputs.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub input_hint: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<RelayInput>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub outputs: Vec<RelayOutput>,
    /// Only in older relays: how a run asked the user. It does nothing.
    #[serde(skip_serializing_if = "UserChannel::is_unset")]
    pub user_channel: UserChannel,
}

/// A named value each run supplies. Briefs reference it as `{name}`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct RelayInput {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// What this value carries. Blank uses text.
    pub kind: PortKind,
    pub required: bool,
}

/// A named result a successful run promises, bound to one step output port.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct RelayOutput {
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// What this value carries. Blank uses text.
    pub kind: PortKind,
    pub required: bool,
    /// The bound step output port, `<step-id>:<port-id>`; blank is a draft.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub from: String,
}

/// A step: the team of agents that does it, or, for a command step, the
/// one command it runs with no seat.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Step {
    pub id: String,
    /// How the seats work together. A command step has none.
    #[serde(skip_serializing_if = "Formation::is_unset")]
    pub formation: Formation,
    pub title: String,
    /// Where the step runs, `<node>/<environment>`; blank runs it on the
    /// coordinator.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub node: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub brief: Option<Brief>,
    /// A command step's one command line, run with `sh -c` in the step's
    /// folder; the relay's inputs reach it as environment variables of
    /// their names. Its stdout, stderr and exit code are its output.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// How long a command step's command may run before Ahjo stops it and
    /// the step fails; absent is [`COMMAND_TIMEOUT_DEFAULT`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_seconds: Option<i64>,
    #[serde(rename = "input")]
    pub inputs: Vec<Port>,
    #[serde(rename = "output")]
    pub outputs: Vec<Port>,
    #[serde(rename = "seat", skip_serializing_if = "Vec::is_empty")]
    pub seats: Vec<Seat>,
}

/// A command step's timeout when its card sets none: ten minutes.
pub const COMMAND_TIMEOUT_DEFAULT: i64 = 600;
/// The longest timeout a command step may set: a day.
pub const COMMAND_TIMEOUT_MAX: i64 = 86_400;

impl Step {
    /// Whether this is a command step: it runs its command, not seats.
    pub fn is_command(&self) -> bool {
        !self.command.trim().is_empty()
    }

    /// The command's timeout in seconds, the default when unset.
    pub fn command_timeout(&self) -> i64 {
        self.timeout_seconds.unwrap_or(COMMAND_TIMEOUT_DEFAULT)
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields, rename_all = "snake_case")]
pub struct Brief {
    pub goal: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub repository: String,
    /// The issue this step serves, when it differs from the run's: a
    /// reference in any written form (`docs/work.md`, References).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub issue: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub links: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Port {
    pub id: String,
    pub label: String,
    /// What an output port carries: `text` (also absent), `file` or
    /// `folder`. Input ports carry no kind.
    #[serde(skip_serializing_if = "PortKind::is_unset")]
    pub kind: PortKind,
}

impl Port {
    /// The port's kind, `text` when unset.
    pub fn kind(&self) -> PortKind {
        self.kind.effective()
    }

    /// The port's label, or its id when it has none.
    pub fn name(&self) -> &str {
        match self.label.trim() {
            "" => &self.id,
            _ => &self.label,
        }
    }
}

/// A position in a step, owning what its seat runs.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields, rename_all = "snake_case")]
pub struct Seat {
    pub id: String,
    pub label: String,
    /// The saved agent's id. Blank means a plain agent, set up by the seat alone.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub agent: String,
    #[serde(skip_serializing_if = "Harness::is_unset")]
    pub harness: Harness,
    /// Blank inherits the agent model. "default" uses the harness default.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub model: String,
    #[serde(skip_serializing_if = "Effort::is_unset")]
    pub effort: Effort,
    pub lead: bool,
}

impl Seat {
    /// Whether the seat names anything to run: a harness, model, effort or agent.
    pub fn staffed(&self) -> bool {
        !self.agent.is_empty()
            || !self.harness.is_unset()
            || !self.model.is_empty()
            || !self.effort.is_unset()
    }

    /// Resolve each optional override against the saved agent.
    pub fn settings(&self, agent: Option<&SavedAgent>) -> SeatSettings {
        let harness = if self.harness.is_unset() {
            agent.map_or(Harness::Unset, |agent| agent.harness)
        } else {
            self.harness
        };
        let effort = if self.effort.is_unset() {
            agent.map_or(Effort::Unset, |agent| agent.effort)
        } else {
            self.effort
        };
        let model = match self.model.as_str() {
            "" => agent.map_or_else(String::new, |agent| agent.model.clone()),
            HARNESS_DEFAULT_MODEL => String::new(),
            model => model.to_owned(),
        };
        SeatSettings {
            harness,
            model,
            effort,
        }
    }

    /// The seat as sentences name it: `"Worker" (w1)`, or `"w1"`.
    pub fn name(&self) -> String {
        if self.label.is_empty() {
            format!("{:?}", self.id)
        } else {
            format!("{:?} ({})", self.label, self.id)
        }
    }
}

/// Explicitly choose a harness's default model instead of inheriting one.
pub const HARNESS_DEFAULT_MODEL: &str = "default";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SeatSettings {
    pub harness: Harness,
    pub model: String,
    pub effort: Effort,
}

/// A criterion with one or more kinds. Its ports are `in`, `pass`, `fail`
/// and `judge`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields, rename_all = "snake_case")]
pub struct Gate {
    pub id: String,
    pub title: String,
    /// Who or what decides.
    pub kinds: Vec<GateKind>,
    /// Free-text intent, never run as a step.
    pub criterion: String,
    /// A code check's profile, its exact version and its parameter.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub check: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub check_version: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub check_value: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
}

pub const GATE_IN: &str = "in";
pub const GATE_PASS: &str = "pass";
pub const GATE_FAIL: &str = "fail";
pub const GATE_JUDGE: &str = "judge";

/// Ends a path on purpose. Its only port is `in`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct End {
    pub id: String,
    pub title: String,
    /// What this path ends with: `done`, `desk` (the step before it posted a
    /// Desk ask, which the run links to) or `rejected`.
    pub outcome: EndOutcome,
}

pub const END_IN: &str = "in";

/// Caps the attempts, time and tokens of one step, or of the whole relay when
/// it covers the Input card. A knob is `None` when the card does not set it.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields, rename_all = "snake_case")]
pub struct Limit {
    pub id: String,
    pub title: String,
    pub scope: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempts: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warn_seconds: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tokens: Option<i64>,
    /// What to do at the cap: `fail` (also when blank) or `best`.
    /// `stop`, waiting for the user, is only read from older relays and runs.
    #[serde(skip_serializing_if = "WhenSpent::is_unset")]
    pub when_spent: WhenSpent,
}

/// A directed wire between `card-id:port-id` endpoints.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Wire {
    pub id: String,
    pub from: String,
    pub to: String,
}

/// An Input card's only port.
pub const INPUT_CARD_OUT: &str = "out";

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn seat_overrides_are_resolved_independently() {
        let agent = SavedAgent {
            harness: Harness::ClaudeCode,
            model: "opus".into(),
            effort: Effort::High,
            ..Default::default()
        };
        let mut seat = Seat::default();
        assert_eq!(
            seat.settings(Some(&agent)),
            SeatSettings {
                harness: Harness::ClaudeCode,
                model: "opus".into(),
                effort: Effort::High,
            }
        );
        seat.harness = Harness::OpenAiCodex;
        seat.effort = Effort::Ultra;
        assert_eq!(
            seat.settings(Some(&agent)),
            SeatSettings {
                harness: Harness::OpenAiCodex,
                model: "opus".into(),
                effort: Effort::Ultra,
            }
        );
        seat.model = HARNESS_DEFAULT_MODEL.into();
        assert_eq!(seat.settings(Some(&agent)).model, "");
        seat.model = "model".into();
        assert_eq!(seat.settings(Some(&agent)).model, "model");
        assert_eq!(Seat::default().settings(None), SeatSettings::default());
    }
}
