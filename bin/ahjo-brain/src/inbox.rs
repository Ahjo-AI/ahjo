//! The notes that were in the brain's inbox, and where they went, as its home
//! tells it.

use ahjo_brain_contract::pages::{FiledListed, FiledPage};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// An inbox note that an agent filed.
#[derive(Clone, Debug, PartialEq)]
pub struct Filed {
    pub title: String,
    /// Where it was caught: `ahjo-brain` here, `chatgpt`, or none said.
    pub origin: String,
    /// When it was filed, in seconds since 1970; none when its home said so in
    /// a way that does not read.
    pub when: Option<i64>,
    /// The pages it went to: where it was moved, or the pages its words
    /// were folded into. None: it was taken out alone.
    pub to: Vec<String>,
    /// It was moved whole to `to`'s one page.
    pub moved: bool,
}

/// The notes filed, the last first.
pub fn filed(listed: FiledListed) -> Vec<Filed> {
    listed.filed.into_iter().map(Filed::from).collect()
}

impl From<FiledPage> for Filed {
    fn from(it: FiledPage) -> Filed {
        let when = OffsetDateTime::parse(&it.time, &Rfc3339).ok();
        Filed {
            title: it.title,
            origin: it.origin,
            when: when.map(OffsetDateTime::unix_timestamp),
            to: it.to,
            moved: it.is_moved,
        }
    }
}
