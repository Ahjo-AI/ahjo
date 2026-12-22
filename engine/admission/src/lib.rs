//! Whether a job that asks for room on this machine may start now, as pure
//! functions: [`decide`] and, for a job that says what kind it is, what to
//! reserve for it from what its kind held before ([`estimate`]). No I/O and
//! no clock: the caller brings the ledger, the readings and the time.
//!
//! Nothing that runs on the machine calls this yet: heavy and gpu-lock
//! admit jobs. The replay (`areas/host/node/examples/replay.rs`) tries it on
//! what they recorded. What Host is for is in `areas/host/README.md`.

mod decide;
pub mod estimate;

pub use decide::*;
