use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Something of an ask that has not arrived where it is to be passed on.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Undelivered {
    /// The desk's key.
    pub desk: String,
    /// The ask.
    pub id: String,
    pub bead: String,
    pub to: Target,
    /// How often it was tried.
    pub tries: i64,
    /// It is tried no more until somebody asks for it.
    pub parked: bool,
    /// Why the last try failed.
    pub why: String,
}

impl std::fmt::Display for Undelivered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let to = match self.to {
            Target::Bead => format!("its Bead {}", self.bead),
            Target::Brain => "the brain".into(),
        };
        let why = match self.why.is_empty() {
            true => "not tried yet",
            false => &self.why,
        };
        write!(f, "{} to {to}: {why}", self.id)
    }
}

/// Where an ask is passed on to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    /// A comment with the answer, and labels that say what is open.
    Bead,
    /// The ask as a page.
    Brain,
}

impl Target {
    pub fn word(self) -> &'static str {
        match self {
            Target::Bead => "bead",
            Target::Brain => "brain",
        }
    }
}
