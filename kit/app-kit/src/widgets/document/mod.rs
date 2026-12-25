//! A Markdown text drawn as a page, each drawn letter knowing the bytes it
//! stands for.

mod copy;
mod draw;
mod edit;
#[cfg(test)]
mod edit_tests;
mod inline;
mod look;
mod map;
#[cfg(test)]
pub(super) mod tests;
mod type_in;
#[cfg(test)]
mod type_in_tests;
mod view;
mod words;

pub use copy::copied;
pub use inline::wiki_len;
pub use look::Look;
pub use map::{Block, Is, Item, Kind, Lays, Names, Piece, Reading, Span, Stretch, Style, read};
pub(super) use map::{codes, fence_at};
pub(super) use type_in::bind_keys;
pub use view::{Document, DocumentEvent, Page};
