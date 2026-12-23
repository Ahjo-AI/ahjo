//! Read-only records of the problems and files a run left.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{EvidenceText, NamedPaths};

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct RunEvidence {
    pub run_id: String,
    pub problems: Vec<RunProblem>,
    pub briefs: Vec<RunBrief>,
    pub files: Vec<RunArtifact>,
    #[serde(default)]
    pub written: Vec<WrittenFile>,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct RunProblem {
    pub seq: u64,
    #[serde(rename = "type")]
    pub kind: String,
    pub card_id: String,
    pub gate_id: String,
    pub code: Option<String>,
    pub reason: EvidenceText,
    /// The paths `reason` names, when it lists what changed in a folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<NamedPaths>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct RunBrief {
    pub step_id: String,
    pub seat_id: String,
    pub attempt: i64,
    pub dispatch_seq: u64,
    pub path: String,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct RunArtifact {
    pub step_id: String,
    pub path: String,
    pub size: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub struct WrittenFile {
    pub path: String,
    pub size: u64,
    /// A folder of dependencies or build output stands as one entry: how
    /// many of the files under it changed, and `size` their bytes
    /// together. 0 for a file.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub files: u64,
    /// `files` is a floor: counting stopped at a bound, and more changed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    /// What a folded folder holds: `dependencies` (`node_modules`, a
    /// virtual environment) or `build output` (a folder that marks itself
    /// a cache with `CACHEDIR.TAG`, as Cargo's `target` does, or
    /// `__pycache__`). Empty for a file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folded: String,
    /// Where the file is while the step's change has not landed in the run
    /// folder: in the step's own copy. Empty once it is at `path`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub copy: String,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}
