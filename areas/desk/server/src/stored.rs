//! The commands for the answers the user stores without sending, and what a
//! session is told that the user discusses them with.

use ahjo_core::{Error, TypedCommand};
use ahjo_desk_contract::{
    ATTACHED_PATH, DiscussionDrop, DiscussionDropped, DiscussionTake, DiscussionTaken, ReadBy,
    SentAnswer, StoredDiscuss, StoredDiscussed, StoredDrop, StoredDropped, StoredList,
    StoredListed, StoredSave, StoredSend, StoredSent,
};
use ahjo_desk_engine::{Discussed, DraftAnswer, Seen, Store};
use ahjo_node_kit::{Command, Effect};
use schemars::JsonSchema;

use crate::{Desk, blocking, media, status, wire};

/// How many of the sessions that asked are offered to discuss with.
const ASKERS: usize = 12;

impl Desk {
    /// The app's command whose answer `run` works out from the records of
    /// every desk.
    fn of_all<C, F>(&self, effect: Effect, run: F) -> Command
    where
        C: TypedCommand<Output: JsonSchema> + JsonSchema + Send + 'static,
        F: Fn(&Store, C) -> Result<C::Output, Error> + Clone + Send + Sync + 'static,
    {
        let store = self.store.clone();
        Command::for_request(effect, move |asked: C| {
            let (store, run) = (store.clone(), run.clone());
            blocking(move || run(&store, asked))
        })
        .with_error_status(status)
        .for_apps()
    }

    pub(crate) fn store_answer(&self) -> Command {
        let (user, media) = (self.settings.user.clone(), self.media.clone());
        self.command(Effect::Writes, move |store, desk, asked: StoredSave| {
            let draft = DraftAnswer {
                by: user.clone(),
                via: None,
                verdict: asked.verdict,
                options: asked.options,
                comment: asked.comment,
                answers: asked.answers,
                attachments: asked.attachments,
            };
            let files = draft.attachments.iter();
            media::came(&media.copies, files, "attach it again")?;
            let seen = Seen {
                stored: asked.stored,
                ..wire::seen(Some(asked.round), None)
            };
            store.store_answer(desk, &asked.id, seen, draft, asked.marks)
        })
        .for_apps()
    }

    pub(crate) fn stored(&self) -> Command {
        self.command(Effect::Reads, |store, desk, asked: StoredList| {
            // Read first: a change after it is one more to read.
            let change = store.stored_change();
            Ok(StoredListed {
                stored: store.stored(desk)?,
                change,
                askers: match asked.askers {
                    true => askers(store, desk)?,
                    false => Vec::new(),
                },
            })
        })
        .for_apps()
    }

    pub(crate) fn send_stored(&self) -> Command {
        self.of_all(Effect::Writes, |store, asked: StoredSend| {
            let done = store.send_stored(&asked.asks, asked.via.as_deref(), asked.to_tell)?;
            let sent = done.sent.into_iter();
            Ok(StoredSent {
                sent: sent.map(|(desk, ask)| SentAnswer { desk, ask }).collect(),
                refused: done.refused,
            })
        })
    }

    pub(crate) fn drop_stored(&self) -> Command {
        self.of_all(Effect::Writes, |store, asked: StoredDrop| {
            store.drop_stored(&asked.asks)?;
            Ok(StoredDropped {})
        })
    }

    pub(crate) fn discuss(&self) -> Command {
        let (user, url) = (self.settings.user.clone(), self.url.clone());
        self.of_all(Effect::Writes, move |store, asked: StoredDiscuss| {
            let (discussion, taken) =
                store.discuss(&asked.asks, &asked.session, &asked.note, asked.tells)?;
            let text = taken.map(|it| message(&it, &user, &url));
            Ok(StoredDiscussed { discussion, text })
        })
    }

    pub(crate) fn take_discussion(&self) -> Command {
        let (user, url) = (self.settings.user.clone(), self.url.clone());
        self.of_all(Effect::Writes, move |store, asked: DiscussionTake| {
            let taken = store.take_discussion(asked.id)?;
            let text = taken.map(|it| message(&it, &user, &url));
            Ok(DiscussionTaken { text })
        })
    }

    pub(crate) fn drop_discussion(&self) -> Command {
        self.of_all(Effect::Writes, |store, asked: DiscussionDrop| {
            store.drop_discussion(asked.id)?;
            Ok(DiscussionDropped {})
        })
    }
}

/// The sessions that asked on `desk`, the last to ask first.
fn askers(store: &Store, desk: &str) -> Result<Vec<String>, Error> {
    let mut asks = store.list(desk)?.0;
    asks.sort_by(|a, b| b.now.created_at.cmp(&a.now.created_at));
    let mut askers: Vec<String> = Vec::new();
    for name in asks.into_iter().filter_map(|ask| ask.now.posted.session) {
        if !name.is_empty() && !askers.contains(&name) {
            askers.push(name);
        }
        if askers.len() == ASKERS {
            break;
        }
    }
    Ok(askers)
}

/// What the session is told: whose thinking it is and what it is not, then
/// each ask in words with the answer stored for it.
fn message(it: &Discussed, user: &str, url: &str) -> String {
    let ids: Vec<&str> = it.asks.iter().map(|ask| ask.id.as_str()).collect();
    let mut parts = vec![format!(
        "[from Ahjo Desk · {user}'s thinking on {}]\n\
             {user} wants to discuss these asks with you. The answers below are what {user} is \
             thinking, not decisions. Start nothing on them, change nothing because of them and \
             pass them on to nobody: an ask is decided only once {user} sends its answer to the \
             session that asked. Reply to {user} here.",
        ids.join(", ")
    )];
    if !it.note.is_empty() {
        parts.push(format!("{user}'s note: {}", it.note));
    }
    for ask in &it.asks {
        let mut text = ask.text(&ask.now, ReadBy::CommandLine);
        let files = ask.now.answer.iter().flat_map(|answer| &answer.attachments);
        for file in files {
            let at = ATTACHED_PATH.trim_start_matches('/');
            let name = media::in_path(&file.name);
            text += &format!("\n{}: {url}{at}/{}?name={name}", file.name, file.hash);
        }
        parts.push(text);
    }
    parts.join("\n\n")
}
