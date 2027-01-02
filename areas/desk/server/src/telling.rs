//! Telling a session: one line, typed once, by Ahjo Swarm's own `ahjo session
//! send`. The saved answer is the truth, and this only a convenience: what
//! does not arrive is shown to the user with why, and never tried again by
//! itself. What keeps the line out of a shell, a question or words half
//! written is that command's.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use ahjo_core::Error;
use ahjo_desk_contract::{SessionTold, TELLING, UntoldTell};
use ahjo_desk_engine::{Line, Store};
use ahjo_node_kit::identity::Identity;
use ahjo_node_kit::{Command, Effect, program};

use crate::{Desk, blocking, status};

/// How soon to go on when the records could not be used.
const AGAIN: Duration = Duration::from_secs(10);

/// Whether this machine has an Ahjo Swarm. `ahjo` alone does not say so: it
/// installs the Desk too.
fn has_swarm() -> bool {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let is_installed = std::env::split_paths(&path).any(|dir| dir.join("ahjo").is_file());
    is_installed && Identity::config_dir().is_ok_and(|dir| Identity::made_in(&dir))
}

/// What to hold while `session` is told: a second line typed meanwhile would
/// find the first in the composer, as if the user had half written it.
fn turn(session: &str) -> Arc<tokio::sync::Mutex<()>> {
    static TURNS: LazyLock<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>> =
        LazyLock::new(Mutex::default);
    let mut turns = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    turns.retain(|_, turn| Arc::strong_count(turn) > 1);
    turns.entry(session.to_owned()).or_default().clone()
}

/// [`tell`]s `session` what `line` says, if that still stands once it is the
/// session's turn; none when it does not.
async fn tell_line(
    store: &Arc<Store>,
    line: Arc<Line>,
    (session, created, pane): (&str, Option<i64>, Option<u32>),
) -> Result<Option<Result<(), String>>, Error> {
    let turn = turn(session);
    let _turn = turn.lock().await;
    let (lines, its) = (store.clone(), line.clone());
    Ok(match blocking(move || lines.stands(&its)).await? {
        true => Some(type_in(session, created, pane, &line.text).await),
        false => None,
    })
}

/// [`type_in`], in its turn.
pub(crate) async fn tell(session: &str, created: Option<i64>, text: &str) -> Result<(), String> {
    let turn = turn(session);
    let _turn = turn.lock().await;
    type_in(session, created, None, text).await
}

/// Types `text` into `session` and presses Enter, if an agent runs there: the
/// session `created` then, in the pane tmux numbers `pane`, where these are
/// known. Fails with why it did not arrive, or may not have.
async fn type_in(
    session: &str,
    created: Option<i64>,
    pane: Option<u32>,
    text: &str,
) -> Result<(), String> {
    let mut send = tokio::process::Command::new("ahjo");
    send.args(["session", "send", session, text, "--agent-only"]);
    send.args(["--wait-for-draft", "--json"]);
    if let Some(created) = created {
        send.args(["--created", &created.to_string()]);
    }
    if let Some(pane) = pane {
        send.args(["--pane", &pane.to_string()]);
    }
    // A server started from an agent's own session does not speak as it.
    send.env_remove("TMUX").env_remove("TMUX_PANE");
    let ran = program::run(send, "ahjo", b"", TELLING).await;
    let ran = ran.map_err(|why| format!("{why}, so it may have been told"))?;
    if ran.status.success() {
        return Ok(());
    }
    let said = [&ran.said, &ran.complained];
    let of_json = |bytes: &&Vec<u8>| {
        let mut said: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        serde_json::from_value::<Error>(said["error"].take()).ok()
    };
    let why = said.iter().find_map(of_json);
    Err(why
        .map(|error| in_words(error, pane.is_some()))
        .unwrap_or_else(|| format!("ahjo session send ended with {}", ran.status)))
}

/// Why a session was not told. The node says what an agent can do about it,
/// so what the user meets most often is said for them. Without the pane the
/// agent `is_in` only the one the session shows was looked at.
fn in_words(error: Error, is_in: bool) -> String {
    match &*error.code {
        "no_session" => "its session has ended".into(),
        "no_pane" => "its agent's pane is gone".into(),
        "no_agent" if !is_in => "no agent runs in the pane it shows".into(),
        "no_agent" => "its agent has quit".into(),
        "no_node" => "Ahjo Swarm is not running".into(),
        "pane_input_blocked" if error.message.contains("half-written message") => {
            "you have a message half written there".into()
        }
        _ => error.message,
    }
}

/// Tells each session that asked of its answer as it is recorded, as long as
/// it is polled. Where there is no Ahjo Swarm nobody is told.
pub(crate) async fn keep_telling(store: Arc<Store>) {
    let mut changes = store.changes();
    let mut telling = tokio::task::JoinSet::new();
    loop {
        changes.borrow_and_update();
        let next = store.clone();
        match blocking(move || next.next_line()).await {
            Ok(Some(line)) => {
                let store = store.clone();
                telling.spawn(async move {
                    if let Err(error) = tell_who_asked(store, line).await {
                        eprintln!("desk: telling a session: {}", error.message);
                    }
                });
                continue;
            }
            Ok(None) => {}
            Err(error) => {
                eprintln!("desk: telling a session: {}", error.message);
                tokio::time::sleep(AGAIN).await;
                continue;
            }
        }
        tokio::select! {
            Some(_) = telling.join_next() => {}
            changed = changes.changed() => if changed.is_err() {
                return;
            },
        }
    }
}

async fn tell_who_asked(store: Arc<Store>, line: Line) -> Result<(), Error> {
    let line = Arc::new(line);
    let typed = match has_swarm() {
        true => {
            let to = (&*line.session, line.created, line.pane);
            tell_line(&store, line.clone(), to).await?
        }
        false => Some(Ok(())),
    };
    match typed {
        Some(typed) => blocking(move || store.typed(&line, &typed)).await,
        None => Ok(()),
    }
}

/// As the user is told that a session was not.
pub(crate) fn not_told(why: String) -> Error {
    Error::new("not_told", why)
}

impl Desk {
    /// Has the line that did not arrive typed in the session the user chose.
    /// Begun, it goes on though whoever asked goes away: nobody else would
    /// record how it ended.
    pub(crate) fn tell_untold(&self) -> Command {
        let (store, settings) = (self.store.clone(), self.settings.clone());
        Command::for_request(Effect::Writes, move |asked: UntoldTell| {
            let (store, settings) = (store.clone(), settings.clone());
            async move {
                let desk = settings.meant(asked.desk.as_deref())?.to_owned();
                let telling = tokio::spawn(tell_by_hand(store, desk, asked));
                (telling.await)
                    .unwrap_or_else(|why| Err(Error::new("store_failed", why.to_string())))
            }
        })
        .with_error_status(status)
        .for_apps()
    }
}

async fn tell_by_hand(
    store: Arc<Store>,
    desk: String,
    asked: UntoldTell,
) -> Result<SessionTold, Error> {
    let (lines, id) = (store.clone(), asked.id);
    let line = blocking(move || lines.untold_line(&desk, &id)).await?;
    let line = Arc::new(line);
    let to = (&*asked.session, asked.created, None);
    let Some(typed) = tell_line(&store, line.clone(), to).await? else {
        let why = "the answer changed meanwhile, or another session took the ask over";
        return Err(Error::new("not_untold", why));
    };
    let neither = |why| format!("{} was not either: {why}", asked.session);
    let ended = typed.clone().map_err(neither);
    blocking(move || store.typed(&line, &ended)).await?;
    typed.map(|()| SessionTold {}).map_err(not_told)
}

#[cfg(test)]
mod tests {
    use ahjo_terminals_contract::{
        HALF_WRITTEN, NO_AGENT, NO_PANE, NO_SESSION, PANE_INPUT_BLOCKED,
    };

    use super::*;

    #[test]
    fn the_common_refusals_of_a_node_are_said_for_the_user() {
        let drafted = format!("the user has a {HALF_WRITTEN} in the composer");
        for (code, message, said) in [
            (NO_SESSION, "why", "its session has ended"),
            (NO_AGENT, "why", "its agent has quit"),
            (NO_PANE, "why", "its agent's pane is gone"),
            ("no_node", "why", "Ahjo Swarm is not running"),
            (
                PANE_INPUT_BLOCKED,
                &*drafted,
                "you have a message half written there",
            ),
            (PANE_INPUT_BLOCKED, "it asks something", "it asks something"),
        ] {
            assert_eq!(in_words(Error::new(code, message), true), said);
        }
        let of_the_shown = in_words(Error::new(NO_AGENT, "why"), false);
        assert_eq!(of_the_shown, "no agent runs in the pane it shows");
    }
}
