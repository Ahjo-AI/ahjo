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

/// Why a change is not known to be done: it was refused or never asked, or
/// it got no answer and may have been done all the same. Its words are had
/// from [`NotConfirmed::said`] alone, so that no page says "Not saved" of
/// what may be saved.
#[derive(Clone, Debug, PartialEq)]
pub struct NotConfirmed(Error);

impl NotConfirmed {
    /// The error, when it says that the change was not done; `None` when it
    /// may have been.
    pub fn not_done(&self) -> Option<&Error> {
        (!may_have_arrived(&self.0)).then_some(&self.0)
    }

    /// Whether it was not done only because the node was not reached: once
    /// it is, this says nothing of it any more.
    pub fn is_unreached(&self) -> bool {
        self.0.code == UNREACHABLE
    }

    /// The words for the user. `failed`, such as "Not saved" or "The hook was
    /// not changed", begins them only when that is so; empty, the reason
    /// stands alone. What may have been done is named from it: "The hook may
    /// have been changed".
    pub fn said(&self, failed: &str) -> String {
        let why = crate::plain(&self.0.message);
        match self.not_done() {
            None => {
                let (what, done) = (failed.strip_prefix("Not ").map(|done| ("It", done)))
                    .or_else(|| failed.rsplit_once(" not "))
                    .unwrap_or(("It", "done all the same"));
                format!(
                    "{}. {} may have been {done}: look before you do it again.",
                    why.trim_end_matches('.'),
                    what.trim_end_matches(" was").trim_end_matches(" were")
                )
            }
            Some(_) if failed.is_empty() => why,
            Some(_) => format!("{failed}: {why}"),
        }
    }
}

impl From<Error> for NotConfirmed {
    fn from(error: Error) -> Self {
        Self(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_was_not_done_is_said_to_have_failed() {
        let said = |code, failed| {
            NotConfirmed::from(Error::new(code, "desk did not answer.")).said(failed)
        };
        for code in [UNREACHABLE, CLOSED, "conflict"] {
            assert_eq!(said(code, "Not saved"), "Not saved: desk did not answer.");
            assert_eq!(said(code, ""), "desk did not answer.");
        }
        for code in [UNANSWERED, INVALID_RESPONSE] {
            for (failed, may_be) in [
                ("", "It may have been done all the same"),
                ("Not saved", "It may have been saved"),
                ("The hook was not changed", "The hook may have been changed"),
                (
                    "Your changes were not saved",
                    "Your changes may have been saved",
                ),
                ("“Do not” was not deleted", "“Do not” may have been deleted"),
            ] {
                let words = format!("desk did not answer. {may_be}: look before you do it again.");
                assert_eq!(said(code, failed), words);
            }
        }
    }
}
