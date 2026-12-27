//! The one way to ask an engine's server something. A server may stop
//! answering, as a tmux that was stopped or hangs does, and whoever asks
//! would wait without end, with all that waits for them: every key a client
//! types goes through one loop. So each question has a limit here, and none
//! is asked of a server known to be silent. The listing, which finds out, and
//! who can wait ([`super::Engine::unhurried`]) ask the backend itself.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::ANSWERS_WITHIN;
use crate::backend::{Attaching, Backend, Reply, Stream};
use crate::{SessionRef, SessionSpec};

/// The server did not answer, so what was asked of it was not done, or is
/// not known to be.
#[derive(Debug)]
pub struct Unanswered {
    /// It was asked, and given up on: it may still do it once it goes on.
    pub was_asked: bool,
}

impl std::fmt::Display for Unanswered {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the terminal's server did not answer")
    }
}

impl std::error::Error for Unanswered {}

pub(super) struct Answering {
    pub backend: Arc<dyn Backend>,
    /// It did not answer its last listing.
    pub is_silent: Arc<AtomicBool>,
}

impl Backend for Answering {
    fn command<'a>(&'a self, args: &'a [&'a str]) -> Reply<'a, String> {
        self.command_within(args, ANSWERS_WITHIN)
    }

    fn command_within<'a>(&'a self, args: &'a [&'a str], wait: Duration) -> Reply<'a, String> {
        Box::pin(async move {
            if self.is_silent.load(Ordering::SeqCst) {
                return Err(Unanswered { was_asked: false }.into());
            }
            let asked = self.backend.command(args);
            tokio::time::timeout(wait, asked)
                .await
                .unwrap_or_else(|_| Err(Unanswered { was_asked: true }.into()))
        })
    }

    fn launch_gate(&self, channel: &str) -> Option<String> {
        self.backend.launch_gate(channel)
    }

    fn has_pane_modes(&self) -> bool {
        self.backend.has_pane_modes()
    }

    fn replies_in_step(&self) -> bool {
        self.backend.replies_in_step()
    }

    fn create_session<'a>(&'a self, spec: &'a SessionSpec) -> Reply<'a, SessionRef> {
        self.backend.create_session(spec)
    }

    fn kill_session<'a>(&'a self, session: &'a SessionRef) -> Reply<'a, ()> {
        self.backend.kill_session(session)
    }

    fn end_session<'a>(&'a self, session: &'a str, created: Option<i64>) -> Reply<'a, ()> {
        self.backend.end_session(session, created)
    }

    fn size<'a>(&'a self, session: &'a str, cols: u16, rows: u16) -> Reply<'a, ()> {
        self.backend.size(session, cols, rows)
    }

    fn stream<'a>(&'a self, args: &'a [&'a str]) -> Reply<'a, Stream> {
        self.backend.stream(args)
    }

    fn attach<'a>(&'a self, session: &'a str) -> Attaching<'a> {
        self.backend.attach(session)
    }
}
