//! A product's own server (ARCHITECTURE.md, Layout): Ahjo Desk's and Ahjo
//! Brain's are built from the same parts as Swarm's node. The product's
//! binary names itself ([`Product`]) and lists its areas; one config file
//! says everything that tells one of its servers from another
//! ([`Instance`]). [`serve`] serves an instance, and [`Instance::call`] runs
//! its commands from the command line, on this machine or another, as
//! [`Args`] reads it.
//!
//! What is Swarm's alone stays out: the node's own commands and view
//! control, the apps it hands out, the connectors' door and naming a node.

mod args;
mod call;
mod instance;
mod server;

pub use args::{Args, BadWords};
pub use call::OLDER_SERVER;
#[cfg(test)]
pub(crate) use instance::find_in;
pub(crate) use instance::well_named;
pub use instance::{Here, Instance, Place, SECTION};
pub(crate) use server::meant;
pub use server::{Held, Server, serve};

/// The header naming the server a request is for, `<product>/<instance>`: a
/// server it does not name refuses it, so a command never acts on another
/// instance, or on Swarm's node, that has taken the port.
pub const SERVER: &str = "ahjo-server";

/// The header on a refusal of a request that named its server and was not
/// taken: the server's release has no such command, or the arguments do not
/// read whole there. Nothing was done.
pub(crate) const NOT_TAKEN: &str = "ahjo-not-taken";

/// A product with a server of its own.
#[derive(Clone, Copy, Debug)]
pub struct Product {
    /// Its command, its MCP server's name and its folder of instances.
    pub name: &'static str,
    /// What the user calls it.
    pub title: &'static str,
    /// The port of an instance whose file names none.
    pub port: u16,
    pub release: Release,
    /// The products whose servers its server connects to
    /// ([`crate::connection`]).
    pub uses: &'static [Product],
}

/// Which release a build is of, and the ones it works with.
#[derive(Clone, Copy, Debug)]
pub struct Release {
    pub version: &'static str,
    /// The oldest release it works with: the one before its own.
    pub serves: &'static str,
}

impl Release {
    /// This build's. `serves` moves with the version in `Cargo.toml`, to the
    /// release that one replaces: here, none is out yet.
    pub const THIS: Release = Release {
        version: crate::VERSION,
        serves: "0.0.1",
    };
}

/// Ahjo Desk: the `desk` command and its server.
pub const DESK: Product = Product {
    name: "desk",
    title: "Ahjo Desk",
    port: 7320,
    release: Release::THIS,
    uses: &[BRAIN],
};

/// Ahjo Brain: the `brain` command and its server.
pub const BRAIN: Product = Product {
    name: "brain",
    title: "Ahjo Brain",
    port: 7330,
    release: Release::THIS,
    uses: &[],
};

/// The products with a server of their own, which `ahjo install` sets up.
/// Each one's program is called by its name, serves an instance with
/// `<name> serve <file>` and says its build with `<name> --version`.
pub const PRODUCTS: &[Product] = &[DESK, BRAIN];
