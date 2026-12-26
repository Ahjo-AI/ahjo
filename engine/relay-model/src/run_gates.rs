//! A run's gates and how each stands.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub struct RunGate {
    pub gate: String,
    pub title: String,
    #[serde(flatten)]
    pub state: GateState,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "snake_case"
)]
pub enum GateState {
    Waiting {
        requested_seq: u64,
    },
    Answered {
        verdict: String,
        by: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        seat_id: Option<String>,
    },
    NotReached,
}
