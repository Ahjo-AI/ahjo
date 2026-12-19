//! The files an Ahjo install holds, as `cargo build` names them: the three
//! apps and `ahjo` itself. The node hands out these and an app's Update
//! takes no other (ARCHITECTURE.md, Install and upgrade).

pub const WINDOWS: &[&str] = &[
    "ahjo-swarm.exe",
    "ahjo-brain.exe",
    "ahjo-desk.exe",
    "ahjo.exe",
];

/// On Linux the node also hands out its products' programs, `desk` and
/// `brain`, which a machine following it takes with the rest.
pub const LINUX: &[&str] = &[
    "ahjo-swarm",
    "ahjo-brain",
    "ahjo-desk",
    "ahjo",
    "desk",
    "brain",
];
