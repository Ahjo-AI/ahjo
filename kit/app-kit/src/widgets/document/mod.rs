//! A Markdown text drawn as a page, each drawn letter knowing the bytes it
//! stands for.

mod copy;
mod draw;
mod look;
#[cfg(test)]
mod tests;
mod view;

pub use ahjo_document::{
    Block, Is, Item, Kind, Lays, Names, Piece, Reading, Span, Stretch, Style, codes, fence_at,
    read, wiki_len,
};
pub use copy::copied;
pub use look::Look;
pub use view::{Document, DocumentEvent, Page};
