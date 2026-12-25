//! A Markdown text drawn as a page, each drawn letter knowing the bytes it
//! stands for.

mod copy;
mod draw;
mod inline;
mod look;
mod map;
#[cfg(test)]
mod tests;
mod view;

pub use copy::copied;
pub use inline::wiki_len;
pub use look::Look;
pub use map::{Block, Is, Item, Kind, Lays, Names, Piece, Reading, Span, Stretch, Style, read};
pub use view::{Document, DocumentEvent, Page};
