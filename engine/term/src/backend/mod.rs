//! Session backends speak tmux's command and control language. A backend owns
//! command execution; callers never need to know whether it is a process or a
//! named pipe.

mod client;
#[cfg(windows)]
pub mod holder;
pub mod tmux;
#[cfg(unix)]
mod tmux_socket;

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use anyhow::{Result, anyhow, bail};

pub use client::{ControlClient, Reader, Watcher, Writer};

pub type Reply<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;
pub type Attaching<'a> = Reply<'a, ControlClient>;

/// A command's output and completion. Dropping either cancels its producer.
pub struct Stream {
    pub reader: Reader,
    pub completion: tokio::task::JoinHandle<Result<()>>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.completion.abort();
    }
}

/// Why a session is not ended: its id is another's by now.
pub const NOT_THAT_SESSION: &str =
    "that session is gone: its server started again and gave its id to another";

/// The error of naming a session where there is none, or no longer that one.
#[derive(Debug)]
pub struct NoSession(pub String);

impl std::fmt::Display for NoSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for NoSession {}

/// One server of sessions, such as one tmux socket or holder.
pub trait Backend: Send + Sync + 'static {
    /// Shell command for a tmux pane to wait for its engine; absent on other backends.
    fn launch_gate(&self, _channel: &str) -> Option<String> {
        None
    }

    /// Whether the backend supports tmux's pane modes and input guard formats.
    fn has_pane_modes(&self) -> bool {
        false
    }

    /// Whether a reply always comes before the output from after it. tmux's
    /// can come after some ([`crate::control`]).
    fn replies_in_step(&self) -> bool {
        false
    }

    /// Start an owned session at a fixed size.
    fn create_session<'a>(&'a self, spec: &'a crate::SessionSpec) -> Reply<'a, crate::SessionRef>;

    /// Kill only if the server generation still matches.
    fn kill_session<'a>(&'a self, session: &'a crate::SessionRef) -> Reply<'a, ()>;

    /// End the session with this id, whoever started it, and what runs in
    /// it. A job its shell detached, or never hangs up, keeps running. With
    /// `created`, only if the session was made then: a server started again
    /// gives the ids out anew.
    fn end_session<'a>(&'a self, session: &'a str, created: Option<i64>) -> Reply<'a, ()> {
        Box::pin(async move {
            if let Some(created) = created {
                let format = "#{session_created}";
                let args = ["display-message", "-p", "-t", session, format];
                if self.command(&args).await?.trim() != created.to_string() {
                    bail!(NoSession(NOT_THAT_SESSION.into()));
                }
            }
            self.command(&["kill-session", "-t", session]).await?;
            Ok(())
        })
    }

    /// Run a command and collect its reply.
    fn command<'a>(&'a self, args: &'a [&'a str]) -> Reply<'a, String>;

    /// [`Backend::command`] for one that may take long: where commands have a
    /// limit ([`crate::engine::Engine::backend`]), it is `wait` instead.
    fn command_within<'a>(&'a self, args: &'a [&'a str], wait: Duration) -> Reply<'a, String> {
        Box::pin(async move {
            (tokio::time::timeout(wait, self.command(args)).await)
                .map_err(|_| anyhow!("{} took too long", args[0]))?
        })
    }

    /// Set a new session's initial size without pinning it.
    fn size<'a>(&'a self, session: &'a str, cols: u16, rows: u16) -> Reply<'a, ()>;

    /// Stream a command's output, reporting errors separately at completion.
    fn stream<'a>(&'a self, args: &'a [&'a str]) -> Reply<'a, Stream>;

    /// Attach without taking part in sizing, pausing panes that fall behind.
    fn attach<'a>(&'a self, session: &'a str) -> Attaching<'a>;
}
