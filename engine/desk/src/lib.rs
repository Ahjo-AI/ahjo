//! Ahjo Desk's records. [`Store`] is the whole interface: open a folder,
//! post a round, answer it, mark it, say something under it, hand it to
//! another session, check a hands job, end it, search, read. Numbering, an ask's status, which round is
//! current and what may be said of it are decided here, and no caller sees
//! the database. What an ask is, is `engine/desk-model`.
//!
//! A record is never changed: an answer changed is a new record, and an
//! ask's status is worked out from its records. The database itself refuses
//! the rest (`schema.sql`).
//!
//! An answer the user stores without sending is no record: it is kept apart
//! (`stored.sql`), overwritten, and becomes a record when it is sent.

mod backup;
mod copies;
mod deliveries;
mod draft;
mod feedback;
mod old;
mod page;
mod patient;
mod store;
mod stored;

pub use backup::{Backed, Lack, Source};
pub use copies::{Copies, Incoming, Waiting, read as hash};
pub use deliveries::{Delivery, Outcome, Telling, Untold};
pub use feedback::{DraftAnswer, DraftComment, Seen, check_is_open, verdicts};
pub use old::{Imported, Old};
pub use page::{About, page};
pub use patient::Patient;
pub use store::{Desk, End, Jobs, Store};
pub use stored::{Discussed, SentStored};
