//! What every Ahjo node is, whatever areas it serves (ARCHITECTURE.md,
//! Node areas): who it is, its config, its server with the trust check, the
//! socket's hello and frame routing, MCP and the CLI over the same commands,
//! and the interfaces areas fill for one another.

pub mod address;
pub mod agent;
mod area;
mod arguments;
pub mod bytes;
pub mod checkout;
pub mod cli;
mod client;
mod closed;
pub mod config;
#[cfg(any(test, feature = "check-outputs"))]
pub mod conforms;
pub mod connection;
pub mod copied;
pub mod drops;
pub mod events;
pub mod from;
pub mod hook;
pub mod identity;
pub mod json;
pub mod listing;
pub mod mcp;
pub mod own;
pub mod private;
pub mod product;
pub mod program;
mod ring;
pub mod serve;
mod setup;
mod view;
pub mod whole_file;

pub use area::{
    AgentTools, Area, BoxFuture, Build, Built, Channel, Client, Command, Effect, Finish,
};
pub use client::{NodeClient, NodeError, Unreachable};
pub use closed::Unopened;
pub use config::Config;
pub use listing::Listing;
pub use mcp::Commands;
pub use serve::{Failure, Liveness, Options, Running, start, start_with};
pub use setup::{Provided, Setup};

/// This build: the package version and, built from Git, its commit
/// (`0.0.1+8cdb58b`). `/api/health`, the hello and `ahjo --version` say it.
pub const VERSION: &str = env!("AHJO_VERSION");

/// The versions this build's commit reaches, newest first
/// (`ahjo_core::versions`).
pub fn versions() -> Vec<ahjo_core::versions::Version> {
    ahjo_core::versions::parse(include_str!(concat!(env!("OUT_DIR"), "/versions.txt")))
}
