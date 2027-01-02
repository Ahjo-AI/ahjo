//! How Swarm's app names a request to a node that got no answer it can use,
//! and whether that request may have been done. The app makes these codes
//! itself. A node uses [`UNREACHABLE`] too, for a product's server that did
//! not answer it.

use crate::Error;

/// The app is closing: nothing was asked.
pub const CLOSED: &str = "closed";
/// What was to be asked did not answer.
pub const UNREACHABLE: &str = "unreachable";
/// The node did not answer, and the request may have reached it.
pub const UNANSWERED: &str = "unanswered";
/// What the node answered does not read.
pub const INVALID_RESPONSE: &str = "invalid_response";

/// Whether `error` says that the request may have been done all the same.
pub fn may_have_arrived(error: &Error) -> bool {
    [UNANSWERED, INVALID_RESPONSE].contains(&error.code.as_str())
}
