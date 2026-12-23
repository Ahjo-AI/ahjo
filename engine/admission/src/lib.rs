//! Whether a job that asks for room on this machine may start now, as pure
//! functions: [`decide`] and, for a job that says what kind it is, what to
//! reserve for it from what its kind held before ([`estimate`]). No I/O and
//! no clock: the caller brings the ledger, the readings and the time.
//!
//! Host's ledger (`areas/host/node/src/admission`) calls it under its lock.
//! `ahjo host run` and `ahjo host change` ask that, and only in a state folder
//! they are given: heavy
//! and gpu-lock still admit this machine's jobs. The replay
//! (`areas/host/node/examples/replay`) tries it on what they recorded. What
//! Host is for is in `areas/host/README.md`.

mod decide;
pub mod estimate;

pub use decide::*;
