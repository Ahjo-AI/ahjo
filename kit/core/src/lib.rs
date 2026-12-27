//! What every Ahjo crate shares, with no I/O: the one error shape, the ids
//! every resource carries, and the frames of the node's socket that are
//! no area's: the envelope, the hello, the peer list and view control.

pub mod apps;
mod command;
pub mod commands;
pub mod connection;
pub mod connector;
mod error;
pub mod fleet;
pub mod frame;
mod hello;
mod id;
pub mod json;
pub mod release;
pub mod versions;
pub mod view;
pub mod zone;

pub use command::TypedCommand;
pub use error::{Error, plain};
pub use frame::Frame;
pub use hello::{ClosedArea, Hello, PROTOCOL};
pub use id::{NodeId, Ref};
