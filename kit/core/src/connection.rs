//! The commands of a server's connections to the servers of other products:
//! Ahjo Desk's server and Swarm's node each use an Ahjo Brain. The server
//! that uses a connection keeps it and is the only one that changes it;
//! `ahjo install` and the apps ask it through these commands. A connection
//! names the other server's instance, which this machine's config folder
//! says where to find, and is on or off.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// List this server's connections to other products, each with whether it
/// works now.
#[derive(Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionList {}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ConnectionsListed {
    /// One for each product this server can use, connected or not.
    pub connections: Vec<ConnectionListed>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
pub struct ConnectionListed {
    /// The product used, such as brain.
    pub product: String,
    /// Its instance; none until one was connected or turned off.
    pub instance: Option<String>,
    pub on: bool,
    /// On, and its server answers.
    pub working: bool,
    /// Why one that is on does not work.
    pub why: Option<String>,
}

/// Connect this server to a product's instance, unless it already has a
/// connection to that product, on or off: install offers each connection
/// once, and what the user turned off stays off.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionCreate {
    /// The product to use, such as brain.
    pub product: String,
    /// Its instance, such as main.
    pub instance: String,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ConnectionCreated {
    /// Whether this made it; false when there was one already.
    pub connected: bool,
    /// The connection as it now is.
    pub connection: Connection,
}

/// Turn this server's connection to a product's instance on or off. Off for
/// an instance other than the one it is connected to changes nothing.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ConnectionEdit {
    /// The product, such as brain.
    pub product: String,
    /// Its instance, such as main.
    pub instance: String,
    pub on: bool,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
pub struct ConnectionEdited {
    /// Whether this changed it.
    pub changed: bool,
    pub connection: Connection,
}

/// One connection as its server keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
pub struct Connection {
    /// The product used, such as brain.
    pub product: String,
    /// Its instance, found by this name in the config folder and nowhere
    /// else.
    pub instance: String,
    pub on: bool,
}

/// What the user calls a product and its instance: `Ahjo Brain`, or
/// `Ahjo Brain "studio"` for one that is not the main one.
pub fn title(product: &str, instance: Option<&str>) -> String {
    let name = match product {
        "brain" => "Ahjo Brain",
        other => other,
    };
    match instance {
        None | Some("main") => name.to_owned(),
        Some(instance) => format!("{name} \"{instance}\""),
    }
}

crate::typed_commands! {
    names NAMES;
    ConnectionList => "connection_list", ConnectionsListed;
    ConnectionCreate => "connection_create", ConnectionCreated;
    ConnectionEdit => "connection_edit", ConnectionEdited;
}
