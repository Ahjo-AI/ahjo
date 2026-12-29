//! Between what a command asks and what the records take.

use ahjo_core::{Error, TypedCommand};
use ahjo_desk_contract as wire;
use ahjo_desk_engine::{DraftAnswer, DraftComment, End, Outcome, Seen, Telling, Untold};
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
    StoredSave,
    StoredList,
    UntoldList,
    UntoldTake,
    UntoldEnd,
    InboxList,
    InboxMarkSeen
);

/// Whose words these are is settled here: an agent's name is not the user's.
pub(crate) fn comment(asked: wire::AskComment, user: &str) -> Result<(Seen, DraftComment), Error> {
    let is_user = asked.author.is_none();
    let author = asked.author.unwrap_or_else(|| user.to_owned());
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
    Ok((seen(asked.round, None), said))
}

pub(crate) fn answer(asked: wire::AskAnswer, user: &str) -> (Seen, DraftAnswer) {
    let given = DraftAnswer {
        by: user.to_owned(),
        via: asked.via,
        verdict: asked.verdict,
        options: asked.options,
        comment: asked.comment,
        answers: asked.answers,
        attachments: asked.attachments,
    };
    let seen = Seen {
        stored: asked.stored,
        ..seen(Some(asked.round), asked.revision)
    };
    (seen, given)
}

pub(crate) fn seen(round: Option<i64>, revision: Option<i64>) -> Seen {
    Seen {
        round,
        revision,
        stored: 0,
    }
}

pub(crate) fn end(how: wire::End, comment: String) -> End {
    match how {
        wire::End::Close => End::Close,
        wire::End::Withdraw => End::Withdraw,
        wire::End::Drop => End::Drop(comment),
    }
}

pub(crate) fn untold(it: Untold) -> wire::Untold {
    let now = it.ask.now;
    wire::Untold {
        id: it.ask.id,
        round: now.round,
        session: now.posted.session.unwrap_or_default(),
        tmux: now.posted.tmux,
        telling: match it.telling {
            Telling::Free => wire::Telling::Free,
            Telling::Held => wire::Telling::Held,
            Telling::Unsure => wire::Telling::Unsure,
        },
        why: it.why,
        claim: match it.telling {
            Telling::Unsure => it.claim,
            Telling::Free | Telling::Held => String::new(),
        },
    }
}

pub(crate) fn outcome(it: wire::Outcome) -> Outcome {
    match it {
        wire::Outcome::Told => Outcome::Told,
        wire::Outcome::NotSent => Outcome::NotSent,
        wire::Outcome::Unsure => Outcome::Unsure,
    }
}
