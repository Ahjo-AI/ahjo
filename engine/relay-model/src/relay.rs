//! A relay: one TOML graph file, `<slug>.relay.toml`, of [`RELAY_SCHEMA`].
//!
//! The file is read only as strict TOML of its schema: a repeated key, a
//! value of the wrong type or a field the schema does not have refuses the
//! whole file with `invalid_definition_source`. Tools, which never ran in
//! Archon, are such a field. Everything else a hand edit can get wrong, such
//! as a broken wire or an unknown step formation, still loads, so validation
//! can name it.

use serde::{Deserialize, Serialize};

use crate::cards::{End, Gate, InputCard, Limit, Step, Wire};
use ahjo_core::Error;

/// The only relay file schema Ahjo reads.
pub const RELAY_SCHEMA: i64 = 9;

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, schemars::JsonSchema)]
#[serde(default, deny_unknown_fields, rename_all = "snake_case")]
pub struct Relay {
    pub schema: i64,
    pub id: String,
    pub slug: String,
    pub title: String,
    /// What its agents' sessions are named under; blank is the slug's
    /// letters and digits ([`Relay::session_prefix`]).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub prefix: String,
    pub rev: i64,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub updated_by: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub updated_at: String,
    /// A relay has one Input card; a file holding several still loads, and
    /// validation names it (`several_input_cards`).
    #[serde(rename = "input_card")]
    pub input_cards: Vec<InputCard>,
    #[serde(rename = "step")]
    pub steps: Vec<Step>,
    #[serde(rename = "gate")]
    pub gates: Vec<Gate>,
    #[serde(rename = "end")]
    pub ends: Vec<End>,
    #[serde(rename = "limit")]
    pub limits: Vec<Limit>,
    #[serde(rename = "wire")]
    pub wires: Vec<Wire>,
}

impl Relay {
    /// Reads a relay file's text.
    pub fn parse(text: &str) -> Result<Relay, Error> {
        let relay: Relay = toml::from_str(text)
            .map_err(|err| Error::new("invalid_definition_source", err.to_string()))?;
        if relay.schema != RELAY_SCHEMA {
            return Err(Error::new(
                "unsupported_schema",
                format!(
                    "relay schema {}; Ahjo reads schema {RELAY_SCHEMA}",
                    relay.schema
                ),
            ));
        }
        Ok(relay)
    }

    /// The relay's Input card, the first when a file holds several.
    pub fn input_card(&self) -> Option<&InputCard> {
        self.input_cards.first()
    }

    pub fn step(&self, id: &str) -> Option<&Step> {
        self.steps.iter().find(|step| step.id == id)
    }

    pub fn gate(&self, id: &str) -> Option<&Gate> {
        self.gates.iter().find(|gate| gate.id == id)
    }

    pub fn end(&self, id: &str) -> Option<&End> {
        self.ends.iter().find(|end| end.id == id)
    }

    pub fn has_input_card(&self, id: &str) -> bool {
        self.input_cards.iter().any(|card| card.id == id)
    }

    /// The title of the card with this id, or "" when it has none.
    pub fn card_title(&self, id: &str) -> &str {
        let titles = (self.steps.iter().map(|n| (&n.id, &n.title)))
            .chain(self.gates.iter().map(|n| (&n.id, &n.title)))
            .chain(self.input_cards.iter().map(|n| (&n.id, &n.title)))
            .chain(self.ends.iter().map(|n| (&n.id, &n.title)))
            .chain(self.limits.iter().map(|n| (&n.id, &n.title)));
        for (card, title) in titles {
            if card == id {
                return title;
            }
        }
        ""
    }

    /// Names a card for the user: its title, or its id when it has none.
    pub fn card_name<'a>(&'a self, id: &'a str) -> &'a str {
        match self.card_title(id).trim() {
            "" => id,
            title => title,
        }
    }
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

/// One relay file as the listing shows it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RelayListing {
    pub slug: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rev: Option<i64>,
    /// How many steps it has, not counting gates; none marks a relay with
    /// no work in it yet.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub steps: usize,
    /// The board's small shape for lists: its cards' kinds in run-order
    /// columns, the wires between them and, on the feed the app's lists
    /// read, the places of a board placed by hand; worked out from the relay
    /// and its layout and never stored. No names or text. None for an empty
    /// board or one whose wires name missing cards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shape: Option<crate::flow::BoardShape>,
    /// Why the file cannot be read, such as a symlink whose target moved;
    /// the other fields are then empty but the slug.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub broken: Option<String>,
}

/// The archived components that remain for one deletion or old comment edit.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct RelayArchive {
    pub slug: String,
    pub archive_id: String,
    pub relay: bool,
    pub layout: bool,
    pub comments: bool,
    /// Comments retained by an older delete, associated only by relay_id.
    pub retained_comments: bool,
}
