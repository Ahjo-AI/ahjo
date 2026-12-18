//! Ahjo Desk's records. [`Store`] is the whole interface: open a folder,
//! post a round, answer it, end an ask, read. Numbering, an ask's status,
//! which round is current and what may be said of it are decided here, and
//! no caller sees the database.
//!
//! A record is never changed: an answer changed is a new record, and an
//! ask's status is worked out from its records ([`Ask`]). The database
//! itself refuses the rest (`schema.sql`).

mod ask;
mod draft;
mod store;

pub use ask::{Answer, Ask, Choice, Posted, Round, Session, Status, Tmux, Verdict, one_line};
pub use draft::{Draft, DraftAnswer, DraftChoice};
pub use store::{Desk, End, Store};
