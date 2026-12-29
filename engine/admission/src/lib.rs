//! Whether a job that asks for room on this machine may start now, as pure
//! functions: [`decide`] and, for a job that says what kind it is, what to
//! reserve for it from what its kind held before ([`estimate`]). No I/O and
//! no clock: the caller brings the ledger, the readings and the time.
//!
//! Host's ledger (`areas/host/node/src/admission`) calls it under its lock.
//! `ahjo host run` and `ahjo host change` ask that, in the state folder they
//! are given. The replay (`areas/host/node/examples/replay`) tries it on what
//! heavy and gpu-lock recorded before Host. What Host is for is in
//! `areas/host/README.md`.

mod decide;
pub mod estimate;

pub use decide::*;
