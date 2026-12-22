//! What a chat is told of the asks: nothing of one kept from chats. It is
//! not there for a chat, in the words said of one that never was, and what
//! is counted leaves it out.
//!
//! A chat runs only the commands in the contract's `OPEN_TO_CHATS`. Those
//! that read reach the records through here, and those that write say so to
//! the records ([`ahjo_desk_engine::Seen::is_chat`]). A desk kept from chats
//! is not in the settings they are given (`Settings::for_chats`).
//!
//! A desk numbers all its asks, and all their changes, in one row. So a chat
//! can see that some numbers are missing, and learns no more than that.

use ahjo_core::Error;
use ahjo_desk_contract::{Ask, AskFound};
use ahjo_desk_engine::{Store, unknown_ask};
use ahjo_node_kit::mcp::chat;

/// `ask`, read with its history, for whoever makes the current call.
pub(crate) fn shown(ask: Ask) -> Result<Ask, Error> {
    match may_know(&ask) {
        true => Ok(ask),
        false => Err(unknown_ask(&ask.id)),
    }
}

/// The asks of a desk by number, and the last change: for a chat, the last
/// one to an ask it may know of.
pub(crate) fn listed(store: &Store, desk: &str) -> Result<(Vec<Ask>, i64), Error> {
    if chat().is_none() {
        return store.list(desk);
    }
    // With their history, which may hold the round that says so.
    let (mut asks, _) = store.since(desk, 0)?;
    asks.retain(may_know);
    let change = asks.iter().map(|ask| ask.revision).max().unwrap_or(0);
    Ok((asks, change))
}

pub(crate) fn found(store: &Store, desk: &str, words: &str) -> Result<Vec<AskFound>, Error> {
    store.search(desk, words, may_know)
}

fn may_know(ask: &Ask) -> bool {
    chat().is_none() || !ask.is_kept_from_chats()
}
