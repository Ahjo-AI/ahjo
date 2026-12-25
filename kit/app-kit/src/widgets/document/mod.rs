//! A Markdown text drawn as a page, each drawn letter knowing the bytes it
//! stands for.

mod copy;
mod inline;
mod map;
#[cfg(test)]
mod tests;

pub use copy::copied;
pub use map::{Block, Is, Item, Kind, Lays, Names, Piece, Reading, Span, Stretch, Style, read};
