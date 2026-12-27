//! Codex's questions, reported by the node. Codex tells no program it runs
//! that it waits for the user, except through hooks the user has to trust in
//! Codex first. So where a launch asked to notify, the node makes the report
//! itself when it reads a question on the session's screen
//! ([`ahjo_term::waiting`]).

use std::collections::HashSet;
use std::sync::{Arc, Weak};

use ahjo_term::engine::SessionInfo;
use ahjo_term::waiting::harness::Harness;

use super::{Kind, one_line};
use crate::agent::session_harness;
use crate::hub::Hub;

/// Reports the questions of Codex sessions until the hub goes.
pub fn follow(hub: &Arc<Hub>) {
    let mut changes = hub.watch();
    let hub: Weak<Hub> = Arc::downgrade(hub);
    tokio::spawn(async move {
        let mut asking = Asking::default();
        while changes.changed().await.is_ok() {
            let Some(hub) = hub.upgrade() else {
                return;
            };
            let Some(hooks) = hub.hooks() else {
                return;
            };
            let sessions = hub.sessions();
            let changed = asking.update(&sessions);
            for session in &changed.answered {
                hooks.codex_answered(session);
            }
            for (session, question) in changed.asked {
                let created = session.facts.as_ref().and_then(|facts| facts.created);
                if hooks.codex_asks(&session.id, created, question) {
                    // Refused only for a session that went meanwhile.
                    let _ =
                        hub.record_event(&session.id, Kind::NeedsInput, one_line(question), None);
                }
            }
        }
    });
}

/// The Codex sessions with a question on screen.
#[derive(Default)]
struct Asking(HashSet<String>);

#[derive(Default)]
struct Changed<'a> {
    /// Those that began to ask, with the question.
    asked: Vec<(&'a SessionInfo, &'a str)>,
    /// Those that ask no more.
    answered: Vec<String>,
}

impl Asking {
    /// Takes the sessions as they are now. A question that follows another
    /// at once is no news: the user is there, answering.
    fn update<'a>(&mut self, sessions: &'a [SessionInfo]) -> Changed<'a> {
        let mut changed = Changed::default();
        self.0.retain(|id| sessions.iter().any(|s| &s.id == id));
        for session in sessions {
            match session.waiting.first() {
                Some((_, question)) => {
                    if session_harness(session) == Some(Harness::Codex)
                        && self.0.insert(session.id.clone())
                    {
                        changed.asked.push((session, question));
                    }
                }
                None => {
                    if self.0.remove(&session.id) {
                        changed.answered.push(session.id.clone());
                    }
                }
            }
        }
        changed
    }
}
