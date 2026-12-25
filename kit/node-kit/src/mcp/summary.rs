//! Answers a chat gets short. A chat pays for every byte of an answer before
//! it can read any of it, so a command whose answer is long gives a chat a
//! summary and everybody else all of it (ahjo-k1dq.14). The commands that do
//! so take the same arguments: `full` for all of it, `limit` for how many of
//! a list, `cursor` for the next ones where there is one list. A summary's
//! `shortened` says what it left out and which of them gives it.

use serde::Serialize;

use super::{chat, through_connectors};

/// Whether to answer with a summary: as `full` says, and when the caller did
/// not say, whether a chat asks. The app, the command line and the node's own
/// areas get all of it, as they did before there were summaries.
pub fn summary(full: Option<bool>) -> bool {
    match full {
        Some(full) => !full,
        None => through_connectors() || chat().is_some(),
    }
}

/// `text` cut to `most` characters, with an … where it was cut.
pub fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", text[..at].trim_end()),
        None => text.to_owned(),
    }
}

/// The bytes `value` takes in an answer.
pub fn size(value: &impl Serialize) -> usize {
    serde_json::to_vec(value).map_or(0, |json| json.len())
}

/// Keeps the first of `items` that take at most `most` bytes in an answer
/// together, one at least, and says whether any went.
pub fn fit<T: Serialize>(items: &mut Vec<T>, most: usize) -> bool {
    let mut taken = 0;
    let fits = items.iter().take_while(|item| {
        // Its comma too.
        taken += size(item) + 1;
        taken <= most
    });
    let fits = fits.count().max(1);
    let is_cut = items.len() > fits;
    items.truncate(fits);
    is_cut
}

/// What a summary's `shortened` says, of the parts that were left out; none
/// when nothing was.
pub fn shortened(left_out: impl IntoIterator<Item = String>) -> Option<String> {
    let left_out: Vec<String> = left_out.into_iter().collect();
    (!left_out.is_empty()).then(|| left_out.join("; "))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_a_chat_gets_a_summary_unasked() {
        assert!(!summary(None));
        assert!(summary(Some(false)));
        let chat = async { (summary(None), summary(Some(true))) };
        let named = super::super::CHAT.scope(Some("Muse".into()), chat).await;
        assert_eq!(named, (true, false));
        let door = super::super::CONNECTOR.scope(true, async { summary(None) });
        assert!(door.await);
    }

    #[test]
    fn a_text_is_cut_between_characters() {
        assert_eq!(cut("äänikirja", 4), "ääni…");
        assert_eq!(cut("ääni", 4), "ääni");
    }

    #[test]
    fn a_list_fits_its_bytes_and_keeps_one() {
        let mut items = vec!["one", "two", "three"];
        assert!(!fit(&mut items, 20));
        assert!(fit(&mut items, 19));
        assert_eq!(items, ["one", "two"]);
        assert!(fit(&mut items, 1));
        assert_eq!(items, ["one"]);
    }
}
