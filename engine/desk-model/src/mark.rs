use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

// Of this, `Tmux` and `GrillAnswer` only the schema is closed: a command refuses
// a field left over itself, and what is stored or answered by a newer Ahjo is
// still read.
/// One thing the user marked: a spot on a picture, or words of the document.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[schemars(deny_unknown_fields)]
pub struct Mark {
    /// Unlike the round's other marks': letters, digits, `_` and `-`.
    pub id: String,
    pub kind: MarkKind,
    /// What the user wrote with it; a rewrite's new words.
    #[serde(default)]
    pub text: String,
    /// `#rrggbb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,

    /// On a picture: its id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub media: Option<String>,
    /// On a picture: where, as shares of its width and height from 0 to 1.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub points: Vec<[f64; 2]>,
    /// On a clip: the second.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frame: Option<u64>,
    /// On a rendered page: the CSS selector of what was marked. `quote` is then its words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selector: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stamp: Option<Stamp>,

    /// On the document: from which character to before which.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<usize>,
    /// The words marked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
    /// On the document: their line and the words around them. The desk adds these.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum MarkKind {
    Pin,
    Pen,
    Ink,
    Arrow,
    Box,
    Text,
    Region,
    Stamp,
    /// The rest are on the document's words.
    Tick,
    Strike,
    Rewrite,
    Note,
}

impl MarkKind {
    pub fn is_on_text(self) -> bool {
        matches!(
            self,
            MarkKind::Tick | MarkKind::Strike | MarkKind::Rewrite | MarkKind::Note
        )
    }

    pub fn word(self) -> &'static str {
        match self {
            MarkKind::Pin => "pin",
            MarkKind::Pen => "pen",
            MarkKind::Ink => "ink",
            MarkKind::Arrow => "arrow",
            MarkKind::Box => "box",
            MarkKind::Text => "text",
            MarkKind::Region => "region",
            MarkKind::Stamp => "stamp",
            MarkKind::Tick => "tick",
            MarkKind::Strike => "strike",
            MarkKind::Rewrite => "rewrite",
            MarkKind::Note => "note",
        }
    }
}

/// What a stamp says of its spot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Stamp {
    Keep,
    Lose,
    Unclear,
}

impl Stamp {
    pub fn word(self) -> &'static str {
        match self {
            Stamp::Keep => "keep",
            Stamp::Lose => "lose",
            Stamp::Unclear => "unclear",
        }
    }
}
