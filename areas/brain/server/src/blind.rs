//! Edits by a chat that may write and not read. A refused one is answered at
//! a time that nothing of the page decides, so that neither the words nor the
//! time of the answer tell whether an old text was there (ahjo-vvs8).

use std::sync::Arc;
use std::time::Duration;

use ahjo_brain_contract::pages::TextEdit;
use ahjo_brain_engine::Brain;
use ahjo_core::Error;
use ahjo_node_kit::{Command, Effect, mcp};
use tokio::sync::Mutex;
use tokio::time::{Instant, sleep_until};

use crate::agent::{EditPage, Receipt, edit, unplaced};
use crate::{status, told};

/// The most bytes that the new texts of such an edit have together. The chat
/// chooses what they cost to check, and that may grow with their square.
const MOST_NEW: usize = 32 * 1024;
/// When a refusal is answered, from when the page was first looked at: twelve
/// times what the dearest edit of [`MOST_NEW`] took, 158 ms in a page of
/// 215 KB on a busy machine, so that a slower one keeps within it too.
const ANSWERED: Duration = Duration::from_secs(2);

/// What the changes of all chats that may not read share.
pub struct Blind {
    /// Held by each until it is answered, one at a time: beside another it
    /// could tell how long that one took.
    pub alone: Mutex<()>,
    /// [`ANSWERED`], but for a test's.
    answered: Duration,
}

impl Blind {
    pub fn new(answered: Duration) -> Blind {
        Blind {
            alone: Mutex::default(),
            answered,
        }
    }

    /// When a refusal that took `took` is answered.
    fn answers(&self, took: Duration) -> Duration {
        let times = took.as_nanos().div_ceil(self.answered.as_nanos()).max(1);
        self.answered * u32::try_from(times).unwrap_or(u32::MAX)
    }
}

/// The time a server is built with. In a debug build a test may say another,
/// in milliseconds.
pub fn answered() -> Duration {
    #[cfg(debug_assertions)]
    if let Some(said) = (std::env::var("BRAIN_ANSWERS_BLIND_IN").ok())
        .and_then(|said| said.parse().ok())
        .filter(|millis| *millis > 0)
    {
        return Duration::from_millis(said);
    }
    ANSWERED
}

/// brain_edit_page. Whoever may read is answered once it is done.
pub fn editing(brain: &Arc<Brain>, folders: &Arc<[String]>, blind: &Arc<Blind>) -> Command {
    let (brain, folders, blind) = (brain.clone(), folders.clone(), blind.clone());
    Command::for_request(Effect::Writes, move |asked: EditPage| {
        let (brain, folders, blind) = (brain.clone(), folders.clone(), blind.clone());
        async move {
            let done = match mcp::may_read() {
                true => off(move || edit(&brain, asked, None)).await,
                false => {
                    let _alone = blind.alone.lock().await;
                    unseen(brain, asked, &blind).await
                }
            };
            done.map_err(|error| told(error, &folders))
        }
    })
    .with_error_status(status)
}

async fn unseen(brain: Arc<Brain>, asked: EditPage, blind: &Blind) -> Result<Receipt, Error> {
    fits(&asked.edits)?;
    // The wait for Git comes before the page is looked at.
    let (waits, name) = (brain.clone(), asked.slug.clone());
    let ready = off(move || {
        let ready = waits.ready();
        ready.map_err(|error| unplaced(&waits, error, &name))
    })
    .await?;
    let from = Instant::now();
    // The turn is given back by the end of this.
    let done = off(move || edit(&brain, asked, Some(ready))).await;
    if done.is_err() {
        sleep_until(from + blind.answers(from.elapsed())).await;
    }
    done
}

fn fits(edits: &[TextEdit]) -> Result<(), Error> {
    let new: usize = edits.iter().map(|edit| edit.new_text.len()).sum();
    match new > MOST_NEW {
        true => Err(Error::new(
            "bad_request",
            format!(
                "the new texts of an edit by a chat that may not read the brain have at most \
                 {MOST_NEW} bytes together, and these have {new}: make several edits of it"
            ),
        )),
        false => Ok(()),
    }
}

/// `work` off the server's own threads, as part of the call.
async fn off<R: Send + 'static>(
    work: impl FnOnce() -> Result<R, Error> + Send + 'static,
) -> Result<R, Error> {
    (mcp::blocking(work).await)
        .unwrap_or_else(|error| Err(Error::new("brain_failed", error.to_string())))
}

#[cfg(test)]
mod tests {
    use std::process::Command as Program;

    use serde_json::{Value, json};

    use super::*;

    /// A brain of one page.
    fn brain(home: &std::path::Path) -> Arc<Brain> {
        let pages = home.join("pages");
        std::fs::create_dir(&pages).unwrap();
        std::fs::write(
            pages.join("oak.md"),
            "# Oak\n\nOak is dear, and it is hard.\n",
        )
        .unwrap();
        for args in [
            &["init", "-q", "-b", "main"][..],
            &["config", "user.name", "Robin"],
            &["config", "user.email", "robin@example.invalid"],
            &["config", "commit.gpgSign", "false"],
            &["add", "-A"],
            &["commit", "-q", "-m", "first"],
        ] {
            let mut git = Program::new("git");
            git.arg("-C").arg(&pages).args(args);
            git.env("GIT_CONFIG_GLOBAL", home.join("none"));
            git.env("GIT_CONFIG_NOSYSTEM", "1");
            assert!(git.status().unwrap().success(), "git {args:?}");
        }
        let brain = Brain::open(&ahjo_brain_engine::Places {
            pages,
            sources: home.join("sources"),
            index: home.join("index"),
            model: None,
            policy: String::new(),
        });
        Arc::new(brain.unwrap())
    }

    fn asked(edits: &[(&str, &str)]) -> Value {
        let edits: Vec<Value> = (edits.iter())
            .map(|(old, new)| json!({"old_text": old, "new_text": new}))
            .collect();
        json!({"slug": "oak", "message": "Mend", "edits": edits})
    }

    #[tokio::test(start_paused = true)]
    async fn every_refusal_is_answered_at_one_time_and_holds_nobody() {
        let home = tempfile::tempdir().unwrap();
        let brain = brain(home.path());
        let tool = editing(&brain, &Arc::from([]), &Arc::new(Blind::new(ANSWERED)));
        let call = |edits: &[(&str, &str)]| {
            let call = mcp::reading(false, (tool.call)(asked(edits)));
            async move {
                let from = Instant::now();
                let answer = call.await;
                (answer, from.elapsed())
            }
        };
        let (wrong, at) = call(&[("no such words", "[[nowhere]]")]).await;
        assert!(at >= ANSWERED, "{at:?}");
        for edits in [
            &[("is dear", "[[nowhere]]")][..],
            &[("is", "[[nowhere]]")],
            &[("is dear", "x y z"), ("no such words", "x")],
            &[("is dear", "x y z"), ("x y z", "is dear")],
        ] {
            assert_eq!(call(edits).await, (wrong.clone(), at), "{edits:?}");
        }

        // Others have their turns while it waits for its time.
        let ((refused, _), ()) = tokio::join!(call(&[("is dear", "[[nowhere]]")]), async {
            tokio::time::sleep(ANSWERED / 2).await;
            let pages = brain.clone();
            let edit = ("is hard".to_owned(), "is very hard".to_owned());
            let done = off(move || pages.edit("oak", &[edit], "Mend")).await;
            assert!(done.unwrap().committed.commit.is_some());
        });
        assert_eq!(refused, wrong);

        // One that is made is answered at once, and too large a one too.
        let (made, at) = call(&[("is dear", "is cheap")]).await;
        assert!(made.is_ok(), "{made:?}");
        assert!(at < ANSWERED, "{at:?}");
        let large = "x".repeat(MOST_NEW / 2 + 1);
        let (refused, at) = call(&[("is cheap", &large), ("no such words", &large)]).await;
        let refused = refused.unwrap_err();
        assert_eq!(refused.code, "bad_request", "{refused}");
        assert!(refused.message.contains("at most 32768 bytes"), "{refused}");
        assert!(at < ANSWERED, "{at:?}");
    }

    /// Beside another it could tell how long that one took.
    #[tokio::test(start_paused = true)]
    async fn changes_are_made_one_at_a_time_until_each_is_answered() {
        let home = tempfile::tempdir().unwrap();
        let (brain, folders) = (brain(home.path()), Arc::from([]));
        let blind = Arc::new(Blind::new(ANSWERED));
        let edits = editing(&brain, &folders, &blind);
        let writes = crate::runs(&brain, &folders, Some(&blind), Effect::Writes, crate::write);
        let page = json!({"path": "ash.md", "text": "# Ash\n", "message": "Add", "new": true});
        let from = Instant::now();
        let timed = |call: ahjo_node_kit::BoxFuture<'static, Result<Value, Error>>| async move {
            let answer = mcp::reading(false, call).await;
            (answer.is_ok(), from.elapsed())
        };
        let wrong = || (edits.call)(asked(&[("no such words", "x")]));
        let (first, second, write) =
            tokio::join!(timed(wrong()), timed(wrong()), timed((writes.call)(page)));
        assert!(!first.0 && first.1 >= ANSWERED, "{first:?}");
        assert!(!second.0 && second.1 >= ANSWERED * 2, "{second:?}");
        assert!(write.0 && write.1 >= ANSWERED * 2, "{write:?}");
    }

    #[test]
    fn one_that_took_longer_is_answered_at_the_next_multiple() {
        assert_eq!(ANSWERED, Duration::from_secs(2));
        let blind = Blind::new(ANSWERED);
        let took = |millis| blind.answers(Duration::from_millis(millis));
        assert_eq!(took(0), ANSWERED);
        assert_eq!(took(2_000), ANSWERED);
        assert_eq!(took(2_001), ANSWERED * 2);
        assert_eq!(took(5_000), ANSWERED * 3);
    }
}
