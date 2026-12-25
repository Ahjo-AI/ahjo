//! What the Desk wears around one project's asks: its paintings, colours
//! and type. All of it may be left out, and what is keeps the app's own.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// A colour is `#rrggbb`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct World {
    /// Behind what is read, and behind what stands out from it.
    pub ground: String,
    pub raised: String,
    /// What divides, and what is written.
    pub line: String,
    pub ink: String,
    pub dim: String,
    /// The window's deeper ground.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub bg: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text2: String,
    /// What takes action and focus.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub light: String,
    /// May be see-through: `#rrggbbaa`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub selection: String,
    /// Font families, of which the first installed is used.
    pub display: Vec<String>,
    pub reading: Vec<String>,
    /// 100 to 900.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_weight: Option<f64>,
    /// The size of what is read, 10 to 30, and of an ask's title, 12 to 48.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub read: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<f64>,
    /// The world's name: its size, 12 to 64, the room between its letters in ems, -0.1 to 1, and whether it is in capitals.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name_track: Option<f64>,
    pub name_upper: bool,
    /// What moves over its painting: mist, embers, dust or gold.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub air: String,
    /// The places it has a painting for, of [`PLACES`], and the clips it has
    /// of its stage, of [`LOOPS`].
    pub paintings: Vec<String>,
}

/// Where a painting is shown: the rail's tile, the answer's band, the
/// list's rows and the stage at rest.
pub const PLACES: [&str; 6] = ["tile", "band", "row1", "row2", "row3", "stage"];

/// The stage as it moves: a clip without a seam, H.264 in MP4. The second is
/// drawn for a stage much taller than it is wide.
pub const LOOPS: [&str; 2] = ["loop", "loop-narrow"];
