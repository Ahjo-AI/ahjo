//! A product's own server (ARCHITECTURE.md, Layout): Ahjo Desk's and Ahjo
//! Brain's are built from the same parts as Swarm's node. The product's
//! binary names itself ([`Product`]) and lists its areas; one config file
//! says everything that tells one of its servers from another
//! ([`Instance`]). [`serve`] serves an instance, and [`Instance::call`] runs
//! its commands from the command line.
//!
//! What is Swarm's alone stays out: the node's own commands and view
//! control, the apps it hands out, the connectors' door and naming a node.

mod instance;
mod server;

pub use instance::{Instance, SECTION};
pub(crate) use server::meant;
pub use server::{Server, serve};

/// The header naming the server a request is for, `<product>/<instance>`: a
/// server it does not name refuses it, so a command never acts on another
/// instance, or on Swarm's node, that has taken the port.
pub const SERVER: &str = "ahjo-server";

/// A product with a server of its own.
#[derive(Clone, Copy, Debug)]
pub struct Product {
    /// Its command, its MCP server's name and its folder of instances.
    pub name: &'static str,
    /// What the user calls it.
    pub title: &'static str,
    /// The loopback port of an instance whose file names no address.
    pub port: u16,
}
