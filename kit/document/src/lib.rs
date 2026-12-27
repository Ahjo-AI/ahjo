//! A Markdown text read as a page shows it, each drawn letter knowing the
//! bytes it stands for. No I/O and no toolkit: the app kit draws what is read
//! here (`widgets::document`), and the brain's engine asks it where code is,
//! so that both have one answer.

mod inline;
mod map;
#[cfg(test)]
mod tests;

pub use inline::wiki_len;
pub use map::{
    Block, Is, Item, Kind, Lays, Names, Piece, Reading, Span, Stretch, Style, closed_code, codes,
    fence_at, quote_mark, read,
};
