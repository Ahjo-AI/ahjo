//! The commands of a server's connectors: the chats outside this machine,
//! such as ChatGPT, that the user lets use it, each with a token of its own
//! and only what the user said when they made it. The server keeps them and
//! is the only one that changes them.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// What a connector may do.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum May {
    /// Read all of it.
    Read,
    /// Have the user's own coding agent answer from it.
    Ask,
    /// Read all of it and change it.
    Write,
}

impl May {
    pub const ALL: [May; 3] = [May::Read, May::Ask, May::Write];

    pub fn word(self) -> &'static str {
        match self {
            May::Read => "read",
            May::Ask => "ask",
            May::Write => "write",
        }
    }

    /// Whether who may do this may do `needed`.
    pub fn covers(self, needed: May) -> bool {
        self == needed || (self, needed) == (May::Write, May::Read)
    }
}

/// Let a chat outside this machine use this server, and get its token, which
/// is told only now.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorAdd {
    /// What the chat is called, such as chatgpt: lowercase letters, digits
    /// and hyphens. Its changes carry the name.
    pub name: String,
    /// What it may do.
    pub may: Vec<May>,
    /// How many days it lasts: a year when left out.
    pub days: Option<u32>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ConnectorAdded {
    pub connector: Connector,
    /// What the chat sends as `Authorization: Bearer`. It is kept nowhere.
    pub token: String,
    /// Where chats are answered; none while no address for them is set.
    pub url: Option<String>,
}

/// List the chats outside this machine that were let use this server, also
/// those that no longer may.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorList {}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ConnectorsListed {
    /// In the order they were made.
    pub connectors: Vec<Connector>,
    /// Where chats are answered; none while no address for them is set.
    pub url: Option<String>,
}

/// End a chat's use of this server. When this answers, no call of it begins
/// any more.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectorRevoke {
    /// The connector's name, as the list has it.
    pub name: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ConnectorRevoked {
    pub connector: Connector,
}

/// One connector as its server keeps it, without its token.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub struct Connector {
    pub name: String,
    pub may: Vec<May>,
    /// When it was made, ended by itself or was ended, as RFC 3339 times.
    pub made: String,
    pub expires: String,
    pub revoked: Option<String>,
    /// When it last called.
    pub used: Option<String>,
    /// Whether a call of it is taken now.
    pub works: bool,
}

crate::typed_commands! {
    names NAMES;
    ConnectorAdd => "connector_add", ConnectorAdded;
    ConnectorList => "connector_list", ConnectorsListed;
    ConnectorRevoke => "connector_revoke", ConnectorRevoked;
}
