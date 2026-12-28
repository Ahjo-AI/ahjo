//! Whether two builds of a product, one that asks and a server that
//! answers, are near enough in release to talk. Machines do not update at
//! the same moment. No release keeps old forms for another: two that are
//! too far apart say so, and name the command that updates the older one.

use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::versions::compare;

/// The oldest release this one talks to; an older one is told to update. It
/// moves with the version in `Cargo.toml`, to the release that one replaces.
pub const SERVES: &str = "0.0.1";

/// The header naming the server a request is for, `<product>/<instance>`: a
/// server it does not name refuses it, so a command never acts on another
/// instance, or on Swarm's node, that has taken the port.
pub const SERVER: &str = "ahjo-server";

/// What a product's server says of itself at `/api/health`, with more.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct Greeting {
    pub product: String,
    pub instance: String,
    pub version: String,
    /// The oldest release it works with.
    pub serves: String,
}

/// Which of the two is too old for the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TooOld {
    Server,
    This,
}

impl Greeting {
    /// Whether a build of release `version` that `serves` another does not
    /// work with this server.
    pub fn too_old(&self, version: &str, serves: &str) -> Option<TooOld> {
        if self.version == version {
            return None;
        }
        // Another version that is no number is not known to be near.
        let is_older = |version: &str, oldest: &str| {
            compare(version, oldest).is_none_or(|order| order == Ordering::Less)
        };
        if is_older(&self.version, serves) {
            Some(TooOld::Server)
        } else if is_older(version, &self.serves) {
            Some(TooOld::This)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_too_far_apart_are_told_which_is_too_old() {
        let server = |version: &str, serves: &str| Greeting {
            product: "lamps".into(),
            instance: "main".into(),
            version: version.into(),
            serves: serves.into(),
        };
        let ours = |server: Greeting| server.too_old("1.2.0", "1.1.0");
        assert_eq!(ours(server("1.2.0", "1.1.0")), None);
        assert_eq!(ours(server("1.1.0", "1.0.0")), None);
        assert_eq!(ours(server("1.3.0+abc1234", "1.2.0")), None);
        assert_eq!(ours(server("1.0.0", "0.9.0")), Some(TooOld::Server));
        assert_eq!(ours(server("1.4.0", "1.3.0")), Some(TooOld::This));
        assert_eq!(ours(server("nightly", "1.2.0")), Some(TooOld::Server));
    }
}
