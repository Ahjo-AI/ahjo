//! A product's own server, as its app and its other clients reach it: what
//! it says it is, and its commands. It may be on another machine and of
//! another release, so every refusal says what to do about it.

use std::sync::OnceLock;
use std::time::Duration;

use ahjo_core::TypedCommand;
use ahjo_core::release::{Greeting, SERVER, SERVES, TooOld};
use serde::Deserialize;

use super::http;
use crate::Error;

/// How long a server may take to say what it is.
const GREETING: Duration = Duration::from_secs(5);
/// How long a command may take whose contract does not say.
const WAIT: Duration = Duration::from_secs(15);

/// Nothing answered, and nothing was asked of it.
pub const NO_ANSWER: &str = "no_answer";
/// Nothing answered, and the request may have reached it.
pub const MAYBE_SENT: &str = "maybe_sent";
/// A proxy answered for a server that is not running.
pub const NOT_RUNNING: &str = "not_running";
/// What answers is another program.
pub const NOT_ONE: &str = "not_its_server";
/// The server does not know the command, so it is older than this app.
pub const OLDER: &str = "older_server";

/// Whether `error` says that nothing answered.
pub fn is_away(error: &Error) -> bool {
    [NO_ANSWER, MAYBE_SENT, NOT_RUNNING].contains(&error.code.as_str())
}

/// A product whose server is asked.
#[derive(Clone, Copy, Debug)]
pub struct Product {
    /// As its server says it (`desk`).
    pub name: &'static str,
    /// As a person reads it (`Ahjo Desk`).
    pub title: &'static str,
    /// What its server is called in a sentence (`the desk`).
    pub who: &'static str,
    /// What to do when a request may have reached it and nothing came back.
    pub unsure: &'static str,
}

impl Product {
    /// What the server at `url` says it is, if this app works with it.
    pub async fn greet(&self, url: &str) -> Result<Greeting, Error> {
        let who = self.who;
        let (status, bytes) = http::send(url, "GET", "/api/health", &[], None, GREETING)
            .await
            .map_err(|e| Error::new(NO_ANSWER, format!("{who} did not answer: {e}")))?;
        if let Some(away) = self.behind_a_proxy(status, &bytes) {
            return Err(away);
        }
        let said: Option<Greeting> = serde_json::from_slice(&bytes).ok();
        let said = said.filter(|it| it.product == self.name).ok_or_else(|| {
            let what = format!("what answers at {url} is no {} server", self.title);
            Error::new(NOT_ONE, what)
        })?;
        let ours = env!("CARGO_PKG_VERSION");
        let upgrade = match said.too_old(ours, SERVES) {
            None => return Ok(said),
            Some(TooOld::Server) => format!("ahjo upgrade on {}", host(url)),
            Some(TooOld::This) => "ahjo upgrade on this machine".to_owned(),
        };
        let theirs = &said.version;
        Err(Error::new(
            "too_far_apart",
            format!("{who}'s server runs {theirs}, too far from this app's {ours}; run {upgrade}"),
        ))
    }

    /// Runs the command `C` names on the server at `url`, which `said` what it
    /// is: another that has taken its port refuses.
    pub async fn call<C: TypedCommand>(
        &self,
        url: &str,
        said: &Greeting,
        request: &C,
    ) -> Result<C::Output, Error> {
        let named = format!("{}/{}", said.product, said.instance);
        let body = serde_json::to_vec(request).map_err(|e| self.unreadable("request", e))?;
        let (path, within) = (format!("/api/call/{}", C::NAME), C::TIMEOUT.unwrap_or(WAIT));
        let (names, body) = (
            [(SERVER, named.as_str())],
            Some(("application/json", &*body)),
        );
        let (status, bytes) = http::send(url, "POST", &path, &names, body, within)
            .await
            .map_err(|e| self.no_answer(&e))?;
        if let Some(away) = self.behind_a_proxy(status, &bytes) {
            return Err(away);
        }
        if (200..300).contains(&status) {
            return serde_json::from_slice(&bytes).map_err(|e| self.unreadable("answer", e));
        }
        let error = refused(status, &bytes);
        Err(match error.code.as_str() {
            "unknown_command" => {
                let (who, version, host) = (self.who, &said.version, host(url));
                let why = format!(
                    "{who}'s server runs {version} and cannot do this yet; run ahjo upgrade on {host}"
                );
                Error::new(OLDER, why)
            }
            _ => error,
        })
    }

    /// Nothing answered: it may have heard, when the request had gone out.
    pub fn no_answer(&self, e: &http::NoAnswer) -> Error {
        let Self { who, unsure, .. } = self;
        if e.maybe_done {
            Error::new(
                MAYBE_SENT,
                format!("{who} did not answer: {e}; it may have heard all the same, so {unsure}"),
            )
        } else {
            Error::new(NO_ANSWER, format!("{who} did not answer: {e}"))
        }
    }

    /// A proxy in front of it (Tailscale serve, a tunnel) answers for it when
    /// nothing listens behind. The server's own refusal with such a status
    /// says why in `body`.
    pub fn behind_a_proxy(&self, status: u16, body: &[u8]) -> Option<Error> {
        let is_its_own = || serde_json::from_slice::<Refusal>(body).is_ok();
        (matches!(status, 502..=504) && !is_its_own()).then(|| {
            let who = self.who;
            let why = format!("{who} is not running (its address answered {status})");
            Error::new(NOT_RUNNING, why)
        })
    }

    /// What it answered does not read as `what`.
    pub fn unreadable(&self, what: &str, e: impl std::fmt::Display) -> Error {
        let why = format!("{}'s {what} does not read: {e}", self.who);
        Error::new("answer_unreadable", why)
    }
}

#[derive(Deserialize)]
struct Refusal {
    error: Error,
}

/// A refusal in the server's own words and code.
pub fn refused(status: u16, body: &[u8]) -> Error {
    match serde_json::from_slice::<Refusal>(body) {
        Ok(body) => body.error,
        Err(_) => Error::new("refused", http::error_text(status, body)),
    }
}

/// The host that `url` names, without its port.
pub fn host(url: &str) -> &str {
    let host = url.split_once("://").map_or(url, |(_, host)| host);
    let host = host.split('/').next().unwrap_or(host);
    match host.rsplit_once(':') {
        // An IPv6 address has colons of its own.
        Some((name, port)) if !port.contains(']') => name,
        _ => host,
    }
}

/// The runtime that an app's requests run on.
pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("ahjo-net")
            .enable_all()
            .build()
            .expect("the network runtime starts")
    })
}

/// Runs `work` on that runtime, off the UI thread.
pub async fn off<T: Send + 'static>(
    work: impl Future<Output = Result<T, Error>> + Send + 'static,
) -> Result<T, Error> {
    (runtime().spawn(work).await).unwrap_or_else(|e| Err(Error::new("task_failed", e.to_string())))
}

/// As [`off`], for work that is only worth doing while somebody waits: once
/// this is dropped, the work is too, and so the request it is at.
pub async fn off_while_held<T: Send + 'static>(
    work: impl Future<Output = Result<T, Error>> + Send + 'static,
) -> Result<T, Error> {
    let mut held = tokio::task::JoinSet::new();
    held.spawn_on(work, runtime().handle());
    match held.join_next().await {
        Some(Ok(done)) => done,
        Some(Err(e)) => Err(Error::new("task_failed", e.to_string())),
        None => Err(Error::new("task_failed", "the work was not begun")),
    }
}

#[cfg(test)]
mod tests {
    use super::host;

    #[test]
    fn a_host_is_named_without_its_port_or_path() {
        assert_eq!(host("http://rig:7330"), "rig");
        assert_eq!(host("http://rig/lamps"), "rig");
        assert_eq!(host("http://[::1]:7330"), "[::1]");
        assert_eq!(host("http://[::1]"), "[::1]");
    }
}
