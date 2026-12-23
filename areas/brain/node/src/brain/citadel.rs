//! Context Citadel's ranked search (`POST /v1/library/search`), which owns the
//! index, the ranking and which collections a search covers, and its writes
//! (`write`, `delete`): Citadel is the brain's one writer, running `brain
//! check` before each commit. Ahjo keeps no search or commit of its own.
//! Citadel trusts loopback callers that send no token, so Ahjo talks to a
//! Citadel on its own machine over plain HTTP.

use ahjo_brain_contract::Found;
use std::path::Path;
use std::time::Duration;

use anyhow::{Result, bail};
use axum::http::{Request, StatusCode, header};
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;
use serde::Deserialize;
use tokio::net::TcpStream;

use super::Precondition;
use super::refusal::Refusal;

/// How many results a search asks for: Citadel's most.
const RESULTS: usize = 50;

/// How long one search may take, connecting included.
const TIMEOUT: Duration = Duration::from_secs(10);

/// How long one write may take: Citadel gives `brain check` and the commit
/// two minutes.
const WRITE_TIMEOUT: Duration = Duration::from_secs(130);

/// The most bytes read from one answer.
const ANSWER_LIMIT: usize = 2 << 20;

#[derive(Clone)]
pub struct Citadel {
    /// `host:port`.
    authority: String,
    /// Any path the service is mounted under, without a trailing `/`.
    prefix: String,
}

#[derive(Deserialize)]
struct Answer {
    results: Vec<Found>,
    #[serde(default)]
    truncated: bool,
}

/// What Citadel did with a write or a removal.
#[derive(Debug, Deserialize)]
pub struct Changed {
    /// The page's path as Citadel names it.
    pub path: String,
    /// False when the page already read that way.
    pub committed: bool,
    /// The commit it made.
    #[serde(default)]
    pub revision: Option<String>,
}

impl Citadel {
    /// The Citadel at `url`, an `http://host[:port][/prefix]` URL.
    pub fn new(url: &str) -> Result<Citadel> {
        let Some(rest) = url.strip_prefix("http://") else {
            bail!("the Citadel URL {url:?} must start with http://");
        };
        let (authority, prefix) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        if authority.is_empty() || authority.contains('@') {
            bail!("the Citadel URL {url:?} names no host");
        }
        let authority = if authority
            .rsplit_once(':')
            .is_some_and(|(_, p)| !p.contains(']'))
        {
            authority.to_owned()
        } else {
            format!("{authority}:80")
        };
        Ok(Citadel {
            authority,
            prefix: prefix.trim_end_matches('/').to_owned(),
        })
    }

    /// Asks Citadel for the pages matching `query`, best first, and whether
    /// it had more than it gave.
    pub async fn search(&self, query: &str) -> Result<(Vec<Found>, bool), Refusal> {
        let failed = |why: String| Refusal::new(StatusCode::BAD_GATEWAY, why);
        let body = serde_json::json!({ "query": query, "limit": RESULTS });
        let (status, body) = tokio::time::timeout(TIMEOUT, self.post("search", &body, None))
            .await
            .map_err(|_| failed("Citadel did not answer in time".to_owned()))?
            .map_err(|error| failed(format!("Citadel did not answer: {error:#}")))?;
        if status != StatusCode::OK {
            return Err(failed(format!("Citadel refused the search ({status})")));
        }
        serde_json::from_slice::<Answer>(&body)
            .map(|answer| (answer.results, answer.truncated))
            .map_err(|_| failed("Citadel answered with something other than results".to_owned()))
    }

    /// Writes `content` to the page at `path` in the checkout at `root` and
    /// commits it, with `message`, as `precondition` allows: Citadel holds the
    /// preconditions for every client (ctx-1hm).
    pub async fn write(
        &self,
        root: &Path,
        path: &str,
        content: &str,
        message: &str,
        precondition: &Precondition,
    ) -> Result<Changed, Refusal> {
        let mut body = serde_json::json!({ "path": path, "content": content, "message": message });
        match precondition {
            Precondition::New => body["new"] = true.into(),
            Precondition::Base(base) => body["base"] = base.as_str().into(),
            Precondition::Replace => body["replace"] = true.into(),
            Precondition::None => {}
        }
        self.change("write", root, &body).await
    }

    /// Removes the page at `path` from the checkout at `root` and commits
    /// that, with `message`.
    pub async fn delete(
        &self,
        root: &Path,
        path: &str,
        message: &str,
        base: Option<&str>,
    ) -> Result<Changed, Refusal> {
        let mut body = serde_json::json!({ "path": path, "message": message });
        if let Some(base) = base {
            body["base"] = base.into();
        }
        self.change("delete", root, &body).await
    }

    /// One write, naming the checkout this node reads (`X-Brain-Root`):
    /// Citadel refuses it when it writes another one. Citadel's refusal
    /// keeps its status and its words.
    async fn change(
        &self,
        route: &str,
        root: &Path,
        body: &serde_json::Value,
    ) -> Result<Changed, Refusal> {
        let failed = |why: String| Refusal::new(StatusCode::BAD_GATEWAY, why);
        let Some(root) = root.to_str() else {
            return Err(failed(format!(
                "the corpus path {} is not text Citadel reads",
                root.display()
            )));
        };
        let (status, answer) =
            tokio::time::timeout(WRITE_TIMEOUT, self.post(route, body, Some(root)))
                .await
                .map_err(|_| failed("Citadel did not answer the write in time".to_owned()))?
                .map_err(|error| failed(format!("Citadel did not answer: {error:#}")))?;
        if status == StatusCode::OK {
            return serde_json::from_slice(&answer).map_err(|error| {
                failed(format!(
                    "Citadel answered the {route} with something other than what it did: {error}"
                ))
            });
        }
        #[derive(Deserialize)]
        struct Refused {
            error: String,
        }
        let why = serde_json::from_slice::<Refused>(&answer)
            .map(|r| r.error.trim().to_owned())
            .unwrap_or_else(|_| format!("status {status}"));
        if matches!(status.as_u16(), 401 | 403) {
            // Citadel does not let this node write: the node's setting is
            // the cause, not the caller.
            return Err(Refusal::new(
                StatusCode::FORBIDDEN,
                format!(
                    "Citadel refused the {route}: {why}. The node's [brain].citadel \
                     (http://{}{}) names a Citadel that does not let this machine write",
                    self.authority, self.prefix
                ),
            ));
        }
        let status = if status.is_client_error() {
            status
        } else {
            StatusCode::BAD_GATEWAY
        };
        Err(Refusal::new(
            status,
            format!("Citadel refused the {route}: {why}"),
        ))
    }

    async fn post(
        &self,
        route: &str,
        body: &serde_json::Value,
        root: Option<&str>,
    ) -> Result<(StatusCode, Vec<u8>)> {
        let stream = TcpStream::connect(&self.authority).await?;
        let (mut sender, connection) =
            hyper::client::conn::http1::handshake(TokioIo::new(stream)).await?;
        tokio::spawn(connection);
        let mut request = Request::post(format!("{}/v1/library/{route}", self.prefix))
            .header(header::HOST, &self.authority)
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(root) = root {
            request = request.header("x-brain-root", root);
        }
        let request = request.body(Full::new(hyper::body::Bytes::from(body.to_string())))?;
        let response = sender.send_request(request).await?;
        let status = response.status();
        let body = Limited::new(response.into_body(), ANSWER_LIMIT)
            .collect()
            .await
            .map_err(|error| anyhow::anyhow!("reading the answer: {error}"))?;
        Ok((status, body.to_bytes().to_vec()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_url() {
        let citadel = Citadel::new("http://127.0.0.1:3000/").unwrap();
        assert_eq!(
            (citadel.authority.as_str(), citadel.prefix.as_str()),
            ("127.0.0.1:3000", "")
        );
        let citadel = Citadel::new("http://brain.local/citadel").unwrap();
        assert_eq!(
            (citadel.authority.as_str(), citadel.prefix.as_str()),
            ("brain.local:80", "/citadel")
        );
        assert_eq!(
            Citadel::new("http://[::1]:3000").unwrap().authority,
            "[::1]:3000"
        );
        assert_eq!(Citadel::new("http://[::1]").unwrap().authority, "[::1]:80");
        assert!(Citadel::new("https://brain.example").is_err());
        assert!(Citadel::new("http://").is_err());
    }
}
