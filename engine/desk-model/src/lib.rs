//! An ask as it reads: its rounds, what each showed, what the user answered
//! and marked, and all of it in words ([`Ask::text`], [`AskLine`]). It is
//! plain data, so the desk area's contract may use it (ARCHITECTURE.md,
//! rule 3). `engine/desk` stores it and decides what may be recorded.
//!
//! The same types are stored and sent, so a field added later is one that
//! what was stored or sent before may lack.

mod answer;
mod ask;
mod delivery;
mod draft;
mod found;
mod mark;
mod option;
mod stored;
mod text;

pub use answer::{
    Answer, COMMAND_LINE, GrillAnswer, Verdict, given_on, marks_counted, option_text,
};
pub use ask::{
    Ask, AskLine, CheckLine, Choice, Comment, Compare, Copied, Doc, Dropped, Ending, JobCheck,
    KINDS, Links, Media, Notice, Posted, Question, Reply, Round, Status, Tmux,
};
pub use delivery::{Target, Undelivered};
pub use draft::{Draft, DraftChoice, DraftDoc, DraftMedia, DraftQuestion, DraftReply};
pub use found::AskFound;
pub use mark::{Mark, MarkKind, Stamp};
pub use option::{label, letter, recommended};
pub use stored::{Discussion, Stored, StoredRef, StoredRefused};
pub use text::ReadBy;

/// Who asked, where neither a name nor a session says so.
pub const AN_AGENT: &str = "an agent";

/// Every word of `text`, on one line.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
