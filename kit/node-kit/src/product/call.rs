//! Running a command on an instance's server, on this machine or at its
//! home ([`Place`]).
//!
//! Machines do not update at the same moment, so a command meets a server
//! of another release. The rule that makes it work: **every release keeps
//! what the release before it sent and understood**. A removal, or a change
//! of meaning, takes two releases: the new form beside the old one, then
//! the old one goes. Each connection first asks the server its release and
//! sends nothing further when the two are more than one apart.
//!
//! In the release with both forms, send the new one and, on
//! [`OLDER_SERVER`], the old one: the server itself says with that refusal
//! that nothing was done ([`super::NOT_TAKEN`]). It refuses a request with a
//! field it does not know, at any depth, so it never drops one unsaid. The
//! types of an answer take such fields, so none has `deny_unknown_fields`.

use std::cmp::Ordering;
use std::time::{Duration, Instant};

use ahjo_core::versions::compare;
use ahjo_core::{Error, TypedCommand};
use axum::body::Body;
use axum::http::Method;
use futures_util::StreamExt;
use serde::Deserialize;

use super::{Instance, Place};
use crate::bytes;
use crate::client::Connection;
use crate::mcp;
use crate::{NodeClient, NodeError, Unreachable};

/// How long a command waits for its whole answer, reaching the server
/// included, unless its contract says longer.
const WAIT: Duration = Duration::from_secs(5);

/// How long of that the server may take to say which release it is.
const GREETING: Duration = Duration::from_secs(4);

/// How long a file being sent may stand still ([`Instance::send`]).
const SILENCE: Duration = Duration::from_secs(60);

/// How long a tool may take over stdio ([`Instance::mcp`]), where no contract
/// says how long its command does.
const TOOL: Duration = Duration::from_secs(300);

/// The refusal of a command, or a field of one, that the server's release
/// does not have yet. Nothing was done.
pub const OLDER_SERVER: &str = "older_server";

/// What a server says of itself at `/api/health`.
#[derive(Deserialize)]
struct Greeting {
    version: String,
    serves: String,
}

impl Instance {
    /// Runs the command `C` names on this instance's server. A refusal keeps
    /// the command's own code. Of those made here, nothing was done on
    /// `no_server` (none answers), `too_far_apart` (two releases or more)
    /// and [`OLDER_SERVER`]; on `timeout` no answer came to a command that
    /// may be done.
    pub async fn call<C: TypedCommand>(&self, request: &C) -> Result<C::Output, Error> {
        let started = Instant::now();
        let who = self.who();
        let internal =
            |what: &str, error| Error::new("internal", format!("{} {what}: {error}", C::NAME));
        let body = serde_json::to_value(request)
            .map_err(|error| internal("request does not encode", error))?;
        let (client, at) = self.client()?;
        let (mut connection, server) = self.greet(&client, &at).await?;

        let path = format!("/api/call/{}", C::NAME);
        let asked = connection.request(Method::POST, &path, Some(body));
        let whole = C::TIMEOUT.unwrap_or(WAIT);
        let within = whole.saturating_sub(started.elapsed());
        let unsure = |why: String| {
            let message = format!("{who} {why}; it may still do {}", C::NAME);
            Error::new("timeout", message)
        };
        let answer = match tokio::time::timeout(within, asked).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(error)) => {
                return Err(match error.downcast::<NodeError>() {
                    Ok(refused) => self.refused::<C>(refused, &server),
                    Err(error) => unsure(format!("broke off ({error:#})")),
                });
            }
            Err(_) => {
                let whole = whole.as_secs_f32();
                return Err(unsure(format!("did not answer within {whole} s")));
            }
        };
        serde_json::from_value(answer).map_err(|error| internal("answer does not read", error))
    }

    /// Sends what is in `file` to the route `path` of its server. However
    /// long that takes, it goes on while bytes move, and is given up once
    /// none has for [`SILENCE`].
    pub async fn send(&self, path: &str, file: std::fs::File) -> Result<(), Error> {
        let who = self.who();
        let broken = |error: String| Error::new("not_sent", format!("{who} {error}"));
        let length = file.metadata().map_err(|error| broken(error.to_string()))?;
        let length = length.len();
        let (client, at) = self.client()?;
        let (mut connection, _) = self.greet(&client, &at).await?;
        let (moved, mut moves) = tokio::sync::watch::channel(());
        let pieces = bytes::stream(file, 0, length).inspect(move |_| {
            moved.send_replace(());
        });
        let request = client.sending(path, Body::from_stream(pieces), length);
        let request = request.map_err(|error| broken(format!("{error:#}")))?;
        let sent = connection.send_raw(request);
        tokio::pin!(sent);
        let silent = || broken(format!("took nothing for {} s", SILENCE.as_secs()));
        let mut is_sending = true;
        let answer = loop {
            tokio::select! {
                answer = &mut sent => break answer,
                next = moves.changed(), if is_sending => is_sending = next.is_ok(),
                () = tokio::time::sleep(SILENCE) => return Err(silent()),
            }
        };
        answer
            .map(drop)
            .map_err(|error| match error.downcast::<NodeError>() {
                Ok(refused) => Error::new(refused.code, refused.message),
                Err(error) => broken(format!("broke off ({error:#})")),
            })
    }

    /// Whether this instance's server answers, and is of a release this
    /// build works with: the refusal says why not, as [`Instance::call`]'s.
    pub async fn answers(&self) -> Result<(), Error> {
        let (client, at) = self.client()?;
        self.greet(&client, &at).await.map(|_| ())
    }

    /// A client of its server, and where this machine reaches it.
    fn client(&self) -> Result<(NodeClient, String), Error> {
        match self.reached_at() {
            Some(at) => Ok((NodeClient::of_server(at.clone(), self.label()), at)),
            None => Err(Error::new(
                "no_server",
                format!("{} is not running", self.who()),
            )),
        }
    }

    /// A connection to its server, which has said it is near this build's
    /// release.
    async fn greet<'c>(
        &self,
        client: &'c NodeClient,
        at: &str,
    ) -> Result<(Connection<'c>, Greeting), Error> {
        let who = self.who();
        let silent = |why: String| {
            let message = format!("{who} does not answer at {at}: {why}");
            Error::new("no_server", message)
        };
        let (connection, server) = match tokio::time::timeout(GREETING, greeted(client)).await {
            Ok(Ok(greeted)) => greeted,
            Ok(Err(error)) => {
                return Err(match error.downcast::<NodeError>() {
                    Ok(refused) if refused.code != "ERROR" => {
                        Error::new(refused.code, refused.message)
                    }
                    Ok(_) => Error::new("wrong_server", format!("{at} is not {who}")),
                    Err(error) => silent(match error.downcast_ref::<Unreachable>() {
                        Some(unreachable) => unreachable.why.clone(),
                        None => format!("{error:#}"),
                    }),
                });
            }
            Err(_) => return Err(silent(format!("nothing within {} s", GREETING.as_secs()))),
        };
        self.is_near(&server)?;
        Ok((connection, server))
    }

    /// Offers this instance's tools for agents ([`mcp::AGENT`]) over stdio,
    /// for an agent that starts its MCP servers as processes: each line of
    /// stdin goes to the server, wherever that is, and its answer to stdout,
    /// until stdin ends. The tools are the server's own, so they are of its
    /// release whatever this machine's is.
    pub async fn mcp(&self) -> Result<(), Error> {
        let server = mcp::Relay {
            who: self.who(),
            at: &|| self.reached_at(),
            path: format!("{}/{}", mcp::PATH, mcp::AGENT),
            meant: Some(self.label()),
            agent: format!("{}-mcp-stdio", self.product.name),
            within: Some(TOOL),
        };
        (mcp::relay(&server).await).map_err(|error| Error::new("internal", format!("{error:#}")))
    }

    /// Refuses a server too old for this build, or one this build is too
    /// old for.
    fn is_near(&self, server: &Greeting) -> Result<(), Error> {
        let ours = self.product.release;
        if server.version == ours.version {
            return Ok(());
        }
        // Another version that is no number is not known to be near.
        let is_older = |version: &str, oldest: &str| {
            compare(version, oldest).is_none_or(|order| order == Ordering::Less)
        };
        let upgrade = if is_older(&server.version, ours.serves) {
            self.upgrade()
        } else if is_older(ours.version, &server.serves) {
            "ahjo upgrade on this machine".to_owned()
        } else {
            return Ok(());
        };
        Err(Error::new(
            "too_far_apart",
            format!(
                "{} runs {}, too far from this command's {}; run {upgrade}",
                self.who(),
                server.version,
                ours.version
            ),
        ))
    }

    /// The refusal as the command's caller hears it.
    fn refused<C: TypedCommand>(&self, refused: NodeError, server: &Greeting) -> Error {
        let ours = self.product.release.version;
        // Builds between two releases have one number, so another build of
        // the same number may be the older.
        let may_be_older =
            server.version != ours && compare(&server.version, ours) != Some(Ordering::Greater);
        if !(may_be_older && refused.not_taken) {
            return Error::new(refused.code, refused.message);
        }
        let lacks = match refused.code.as_str() {
            "unknown_command" => C::NAME.to_owned(),
            _ => format!("all of {} ({})", C::NAME, refused.message),
        };
        Error::new(
            OLDER_SERVER,
            format!(
                "{} runs {} and does not have {lacks} yet; run {}",
                self.who(),
                server.version,
                self.upgrade()
            ),
        )
    }

    /// What brings its server up to date, where.
    fn upgrade(&self) -> String {
        match &self.place {
            Place::Here(_) => "ahjo upgrade on this machine".into(),
            Place::Home(home) => format!("ahjo upgrade on {}", home.host()),
        }
    }
}

/// A connection, and what the server on it says it is.
async fn greeted(client: &NodeClient) -> anyhow::Result<(Connection<'_>, Greeting)> {
    let mut connection = client.connect().await?;
    let said = connection.request(Method::GET, "/api/health", None).await?;
    Ok((connection, serde_json::from_value(said)?))
}
