//! Between what a command asks and what the records take.

use ahjo_core::{Error, TypedCommand};
use ahjo_desk_contract as wire;
use ahjo_desk_engine::{DraftAnswer, DraftComment, End, Seen};
use schemars::JsonSchema;

/// A command that names its desk.
pub(crate) trait OnDesk:
    TypedCommand<Output: JsonSchema> + JsonSchema + Send + 'static
{
    fn desk(&self) -> Option<&str>;
}

macro_rules! on_desk {
    ($($command:ident),*) => {$(
        impl OnDesk for wire::$command {
            fn desk(&self) -> Option<&str> {
                self.desk.as_deref()
            }
        }
    )*};
}

on_desk!(
    AskAnswer,
    AskDone,
    AskMark,
    AskShow,
    AskRead,
    AskList,
    AskSync,
    AskEnd,
    AskComment,
    AskTake,
    AttachmentList,
    InboxList,
    InboxMarkSeen
);

/// Whose words these are is settled here: an agent's name is not the user's,
/// and a `chat` that calls speaks as itself.
pub(crate) fn comment(
    asked: wire::AskComment,
    user: &str,
    chat: Option<String>,
) -> Result<(Seen, DraftComment), Error> {
    let is_chat = chat.is_some();
    if is_chat && (asked.author.is_some() || asked.session.is_some()) {
        return Err(Error::new(
            "bad_ask",
            "a chat's comment is in the chat's own name: leave out author and session",
        ));
    }
    let author = chat.or(asked.author);
    let is_user = author.is_none();
    let author = author.unwrap_or_else(|| user.to_owned());
    if !is_user && author.trim().to_lowercase() == user.to_lowercase() {
        return Err(Error::new(
            "bad_ask",
            format!("an agent does not speak as {user}, whose words come from the desk"),
        ));
    }
    let said = DraftComment {
        author,
        is_user,
        session: asked.session,
        text: asked.text,
    };
    let seen = Seen {
        is_chat,
        ..seen(asked.round, None)
    };
    Ok((seen, said))
}

/// The user's answer; from a `chat`, what they said there. Whether they did,
/// no server can tell: that it came that way is recorded with it.
pub(crate) fn answer(
    asked: wire::AskAnswer,
    user: &str,
    chat: Option<String>,
) -> Result<(Seen, DraftAnswer), Error> {
    let is_chat = chat.is_some();
    let refused = match &asked {
        _ if !is_chat => None,
        asked if asked.via.is_some() => {
            Some("the desk itself records which chat an answer came from: leave out via")
        }
        asked if asked.revision.is_none() => {
            Some("an answer from a chat names the revision of the ask the user was shown")
        }
        asked if !asked.attachments.is_empty() => Some("an answer from a chat brings no files"),
        _ => None,
    };
    if let Some(why) = refused {
        return Err(Error::new("bad_ask", why));
    }
    let given = DraftAnswer {
        by: user.to_owned(),
        via: chat.or(asked.via),
        verdict: asked.verdict,
        options: asked.options,
        comment: asked.comment,
        answers: asked.answers,
        attachments: asked.attachments,
    };
    let seen = Seen {
        is_chat,
        ..seen(Some(asked.round), asked.revision)
    };
    Ok((seen, given))
}

pub(crate) fn seen(round: Option<i64>, revision: Option<i64>) -> Seen {
    Seen {
        round,
        revision,
        is_chat: false,
    }
}

pub(crate) fn end(how: wire::End, comment: String) -> End {
    match how {
        wire::End::Close => End::Close,
        wire::End::Withdraw => End::Withdraw,
        wire::End::Drop => End::Drop(comment),
    }
}
