//! Shared Work wire types and channel constants.

pub mod commands;
pub mod item;
pub mod list;
pub mod model;
mod resolver;
pub mod standing;
pub mod text;
/// The syntax of a work item's reference, for pages that recognise one in text.
pub use ahjo_issue_ref as issue_ref;
pub use ahjo_issue_ref::IssueRef;
pub use item::{Family, Item, Relation, TextPart};
pub use list::{Line, List, Listed};
pub use model::*;
pub use resolver::{Found, Resolver, Resolving};
pub use standing::{Board, Live, OpenRun, Reason, Stand, Standing, Worker};
/// Watch the snapshot (1), stop watching (0), or watch and read everything
/// again now (2), a Refresh press; up.
pub const WATCH: u8 = 0x98;
/// The snapshot as JSON, without the items' text; down.
pub const SNAPSHOT: u8 = 0x90;
/// Every frame kind of the issue area, both ways.
pub const KINDS: ahjo_core::frame::Kinds = &[SNAPSHOT..=SNAPSHOT, WATCH..=WATCH];

/// `0x98`, 2: watch, and read everything again now.
pub fn refresh() -> Vec<u8> {
    vec![WATCH, 2]
}

/// `0x90` and the snapshot as JSON, without the items' text.
pub fn snapshot(snapshot: &Snapshot) -> Vec<u8> {
    ahjo_core::frame::framed(SNAPSHOT, &snapshot.lean())
}

pub const BAD_REQUEST: &str = "bad_request";
pub const TRACKER_ERROR: &str = "tracker_error";
/// A change its tracker never answered: it may have been made or not, so look
/// before making it again.
pub const CHANGE_UNKNOWN: &str = "change_unknown";
/// A change that was made, and only reading it back failed: do not make it
/// again.
pub const CHANGE_MADE: &str = "change_made";
/// A reference that names no item this node can place: not a reference, a
/// Bead id no configured store's prefix matches, or one several share.
pub const INVALID_REFERENCE: &str = "invalid_reference";
/// A reference placed in a store that does not hold the item.
pub const NOT_FOUND: &str = "not_found";
/// A Beads project whose folder holds no store, or a folder that is not one
/// of this node's projects.
pub const NO_STORE: &str = "no_store";
/// A field's value the tracker does not take: a status, type or priority.
pub const INVALID_VALUE: &str = "invalid_value";
/// A blocking link that would close a loop.
pub const CYCLE: &str = "cycle";
/// A claim on an item someone else holds.
pub const CLAIMED: &str = "claimed";
/// A claim on a closed item.
pub const NOT_CLAIMABLE: &str = "not_claimable";
/// A change the item's tracker cannot make, such as a GitHub issue's priority.
pub const NOT_SUPPORTED: &str = "not_supported";
/// A link to an item in another store or tracker.
pub const OTHER_STORE: &str = "other_store";
/// An unlink of a link that is not there.
pub const NOT_LINKED: &str = "not_linked";
/// A link between two items already linked another way.
pub const LINK_CONFLICT: &str = "link_conflict";
/// A cursor this listing did not give, or whose project is gone.
pub const INVALID_CURSOR: &str = "invalid_cursor";

/// A request to file an item in a configured project.
#[derive(Debug, serde::Deserialize)]
pub struct Create {
    pub project: String,
    pub title: String,
    pub description: String,
    #[serde(rename = "type", default = "default_kind")]
    pub kind: String,
    #[serde(default)]
    pub acceptance: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub design: Option<String>,
}

fn default_kind() -> String {
    "bug".into()
}
