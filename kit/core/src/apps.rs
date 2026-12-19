//! The files an Ahjo install holds, as `cargo build` names them: the three
//! apps and `ahjo` itself. The node hands out these and an app's Update
//! takes no other (ARCHITECTURE.md, Install and upgrade). A machine that
//! installs from a node reports to it what it holds ([`Report`]).

use serde::{Deserialize, Serialize};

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

/// What a machine that installs from a node tells that node of itself:
/// what is installed there now and how its last update went. A Linux
/// machine following the node (`ahjo install --follow`) sends one after
/// each update and at least twice a day; an install of the apps, when an
/// app checks for an update. Each report is the machine's whole state, so
/// the node keeps only the latest from each (`ahjo installed` on the node
/// lists them).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// The device's name, as its node names it: `laptop`.
    pub device: String,
    /// The account on it: one device may have several that install.
    pub user: String,
    /// `linux`, `wsl` or `windows`.
    pub environment: String,
    pub products: Vec<ReportedProduct>,
    /// Whether it updates by itself, for a machine that can.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub automatic: Option<bool>,
    /// The last update, by hand or by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<Attempt>,
    /// When the node that keeps it had it, by that node's clock: seconds
    /// since 1970. Set by the node, never by the machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_at: Option<u64>,
}

/// One product installed on a machine that reports.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReportedProduct {
    /// `swarm`, `desk`, `brain`, or an app's or command's file name.
    pub product: String,
    /// The instance, for a product that has them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    /// The build it is: `0.0.1+8cdb58b`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// `ok`, `not answering` or `stopped`, for a server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<String>,
}

/// One update and how it ended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Attempt {
    /// Seconds since 1970.
    pub at: u64,
    /// `updated`, `current` or `failed`.
    pub outcome: String,
    /// The version it went to, or found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<crate::Error>,
}

/// The longest name a report may give a device, user or environment.
const NAME_LONGEST: usize = 100;

/// The longest machine name, within what a file name may be.
const MACHINE_LONGEST: usize = 200;

impl Report {
    /// The machine the report is from, as one name: `user@device+environment`,
    /// so two accounts on one device, or WSL and Windows on one laptop, stay
    /// apart. Names are taken in lower case, as Windows' are; any other
    /// character than a letter, digit, `-`, `_` or `.` is written `%XX` for
    /// each of its bytes, so two different names never give one machine and
    /// the name is a file name. `None` when a name is empty or too long.
    pub fn machine(&self) -> Option<String> {
        let names = [&self.user, &self.device, &self.environment];
        if names
            .iter()
            .any(|name| name.trim().is_empty() || name.len() > NAME_LONGEST)
        {
            return None;
        }
        let safe = |name: &str| -> String {
            let mut out = String::new();
            for byte in name.trim().to_lowercase().bytes() {
                match byte {
                    b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => out.push(byte as char),
                    _ => out.push_str(&format!("%{byte:02X}")),
                }
            }
            out
        };
        let machine = format!(
            "{}@{}+{}",
            safe(&self.user),
            safe(&self.device),
            safe(&self.environment)
        );
        (machine.len() <= MACHINE_LONGEST).then_some(machine)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(user: &str, device: &str, environment: &str) -> Report {
        Report {
            device: device.into(),
            user: user.into(),
            environment: environment.into(),
            products: vec![],
            automatic: None,
            last: None,
            seen_at: None,
        }
    }

    #[test]
    fn a_machine_is_named_by_its_account_device_and_environment() {
        assert_eq!(
            report("perttu", "Laptop", "windows").machine().as_deref(),
            Some("perttu@laptop+windows")
        );
        assert_ne!(
            report("perttu", "laptop", "wsl").machine(),
            report("perttu", "laptop", "windows").machine()
        );
        // Every other character is written out, so names stay apart and
        // none leaves the folder.
        assert_eq!(
            report("../x", "a/b", "linux").machine().as_deref(),
            Some("..%2Fx@a%2Fb+linux")
        );
        assert_ne!(
            report("u", "a/b", "linux").machine(),
            report("u", "a-b", "linux").machine()
        );
        assert_ne!(
            report("u", "a+b", "linux").machine(),
            report("u", "a", "b+linux").machine()
        );
        assert_eq!(report("", "a", "linux").machine(), None);
        assert_eq!(report("u", &"d".repeat(101), "linux").machine(), None);
        assert_eq!(report("u", &"/".repeat(100), "linux").machine(), None);
    }
}
