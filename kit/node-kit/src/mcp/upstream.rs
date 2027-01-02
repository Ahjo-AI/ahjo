//! Another MCP server whose tools a tool set forwards
//! ([`super::ToolSet::forward`]). An area names it, as the brain area names
//! the brain's own MCP bridge, and the set lists its tools as that server
//! lists them and calls them through it: a client sees the server's own
//! names, schemas, descriptions and errors, not Ahjo's version of them.
//!
//! It is reached as a stateless server over plain HTTP: one JSON-RPC
//! message per POST, answered with JSON, no `initialize`. When it does not
//! answer, the set keeps listing the tools it listed last, and a call says
//! that it did not answer as the tool's error; nothing is dropped silently.

use std::sync::Mutex;
use std::time::Duration;

use ahjo_core::Error;
use anyhow::{Result, bail};
use axum::http::{Request, StatusCode, header};
use http_body_util::{BodyExt, Full, Limited};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::net::TcpStream;

/// How long a tool list may take, connecting included.
const LIST_TIMEOUT: Duration = Duration::from_secs(10);

/// How long one call may take: a question the brain answers from several
/// pages runs a model.
const CALL_TIMEOUT: Duration = Duration::from_secs(300);

/// The most bytes read from one answer.
const ANSWER_LIMIT: usize = 16 << 20;

/// An MCP server a tool set forwards to.
pub struct Upstream {
    /// As configured, for messages.
    url: String,
    /// `host:port`.
    authority: String,
    /// The path its JSON-RPC answers on.
    path: String,
    /// What it is, as an error names it: "the brain's MCP bridge".
    who: String,
    /// Its tools as it last listed them, kept while it does not answer.
    last: Mutex<Option<Listed>>,
    authorization: Option<header::HeaderValue>,
}

/// What a server listed.
#[derive(Clone, Debug)]
pub(super) struct Listed {
    pub tools: Vec<Value>,
    /// Its tools' old names that still answer, each with the name now
    /// ([`super::RENAMED`]). A server that is not Ahjo's says none.
    renamed: Value,
}

impl Listed {
    /// The tool that is called `name`, or was, with its name now.
    pub(super) fn tool(&self, name: &str) -> Option<(&str, &Value)> {
        let named = |name: &str| self.tools.iter().find(|tool| tool["name"] == name);
        let tool = named(name).or_else(|| named(self.renamed.get(name)?.as_str()?))?;
        Some((tool["name"].as_str()?, tool))
    }
}

/// What a forwarded call came back as: the server's own result, or its own
/// JSON-RPC error.
pub(super) enum Answer {
    Result(Value),
    Refused {
        code: i64,
        message: String,
        data: Option<Value>,
    },
}

impl Upstream {
    /// The server at `url`, an `http://host[:port][/path]` URL, called
    /// `who` in errors.
    pub fn new(url: &str, who: impl Into<String>) -> Result<Upstream> {
        let Some(rest) = url.strip_prefix("http://") else {
            bail!("the MCP server URL {url:?} must start with http://");
        };
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        if authority.is_empty() || authority.contains('@') {
            bail!("the MCP server URL {url:?} names no host");
        }
        let authority = if authority
            .rsplit_once(':')
            .is_some_and(|(_, p)| !p.contains(']'))
        {
            authority.to_owned()
        } else {
            format!("{authority}:80")
        };
        Ok(Upstream {
            url: url.to_owned(),
            authority,
            path: if path.is_empty() {
                "/".into()
            } else {
                path.into()
            },
            who: who.into(),
            last: Mutex::new(None),
            authorization: None,
        })
    }

    pub(super) fn with_token(mut self, token: &str) -> Result<Self> {
        let address: std::net::SocketAddr = self.authority.parse()?;
        if !address.ip().is_loopback() {
            bail!("an authenticated MCP bridge must have a loopback address");
        }
        let token = token.trim();
        if token.len() < 32 || !token.bytes().all(|c| c.is_ascii_graphic()) {
            bail!("invalid MCP bridge credential");
        }
        let mut header = header::HeaderValue::from_str(&format!("Bearer {token}"))?;
        header.set_sensitive(true);
        self.authorization = Some(header);
        Ok(self)
    }

    /// Its tools as it lists them now; while it does not answer, those it
    /// listed last, and an error only when it never has.
    pub(super) async fn tools(&self) -> Result<Listed, Error> {
        self.tools_within(LIST_TIMEOUT).await
    }

    /// [`Upstream::tools`], waiting at most `within` for the list of now.
    pub(super) async fn tools_within(&self, within: Duration) -> Result<Listed, Error> {
        let params = json!({ "_meta": { super::RENAMED: true } });
        let listed = match self.rpc("tools/list", params, within).await {
            Ok(Answer::Result(result)) => match result.get("tools") {
                Some(Value::Array(tools)) => Ok(Listed {
                    tools: tools.clone(),
                    renamed: result["_meta"][super::RENAMED].clone(),
                }),
                _ => Err(self.unavailable("listed no tools".into())),
            },
            Ok(Answer::Refused { code, message, .. }) => {
                Err(self.unavailable(format!("refused to list its tools: {message} ({code})")))
            }
            Err(error) => Err(error),
        };
        let mut last = self.last.lock().expect("the last tool list");
        match listed {
            Ok(tools) => {
                *last = Some(tools.clone());
                Ok(tools)
            }
            Err(error) => match last.as_ref() {
                Some(tools) => {
                    eprintln!("ahjo: {error}; listing its tools as it listed them last");
                    Ok(tools.clone())
                }
                None => Err(error),
            },
        }
    }

    /// Calls its tool `name` with `arguments`, as it is: its result and its
    /// errors are the server's own. A chat's call says which chat's it is,
    /// and an agent session's which session's.
    pub(super) async fn call(&self, name: &str, arguments: Value) -> Result<Answer, Error> {
        let mut params = json!({ "name": name, "arguments": arguments });
        if let Some(chat) = super::chat() {
            params["_meta"][super::FOR_CHAT] = chat.into();
        }
        if let Some(sender) = crate::from::sender() {
            params["_meta"][crate::from::META] = json!(sender);
        }
        self.rpc("tools/call", params, CALL_TIMEOUT).await
    }

    /// What its tool `name` answers to `arguments`, for an area that reads it
    /// itself; the tool's refusal is the error.
    pub async fn ask(&self, name: &str, arguments: Value) -> Result<Value, Error> {
        let mut result = match self.call(name, arguments).await? {
            Answer::Result(result) => result,
            Answer::Refused { message, .. } => return Err(Error::new("refused", message)),
        };
        if result["isError"] == true {
            let said = result["content"][0]["text"].as_str();
            return Err(Error::new("refused", said.unwrap_or("it gave no reason")));
        }
        Ok(result["structuredContent"].take())
    }

    async fn rpc(&self, method: &str, params: Value, within: Duration) -> Result<Answer, Error> {
        let message = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params });
        let (status, body) = tokio::time::timeout(within, self.post(&message))
            .await
            .map_err(|_| self.unreachable(format!("no answer within {} s", within.as_secs())))??;
        // Only a JSON-RPC answer is the server's own: a result is an object
        // (whose `_meta`, if any, is one too), an error an object with an
        // integer code. Anything else, as a transport's `{"error": "..."}`
        // with a 401, is said with its status.
        let answer: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        if answer["jsonrpc"] == "2.0" {
            if let Some(result) = answer.get("result")
                && result.is_object()
                && result.get("_meta").is_none_or(Value::is_object)
            {
                return Ok(Answer::Result(result.clone()));
            }
            if let Some(error) = answer.get("error")
                && let Some(code) = error["code"].as_i64()
            {
                return Ok(Answer::Refused {
                    code,
                    message: error["message"].as_str().unwrap_or_default().to_owned(),
                    data: error.get("data").cloned(),
                });
            }
        }
        let said: String = if self.authorization.is_some() {
            String::new()
        } else {
            String::from_utf8_lossy(&body)
                .trim()
                .chars()
                .take(200)
                .collect()
        };
        Err(self.unavailable(format!(
            "answered {status} without a JSON-RPC answer{}",
            if said.is_empty() {
                String::new()
            } else {
                format!(": {said}")
            }
        )))
    }

    async fn post(&self, message: &Value) -> Result<(StatusCode, Vec<u8>), Error> {
        let stream = TcpStream::connect(&self.authority)
            .await
            .map_err(|error| self.unreachable(error.to_string()))?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|error| self.unreachable(error.to_string()))?;
        tokio::spawn(async move {
            let _ = connection.await;
        });
        let mut request = Request::post(&self.path)
            .header(header::HOST, &self.authority)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::ACCEPT, "application/json")
            .body(Full::new(hyper::body::Bytes::from(message.to_string())))
            .map_err(|error| self.unreachable(error.to_string()))?;
        if let Some(value) = &self.authorization {
            request
                .headers_mut()
                .insert(header::AUTHORIZATION, value.clone());
        }
        let response = sender
            .send_request(request)
            .await
            .map_err(|error| self.unreachable(error.to_string()))?;
        let status = response.status();
        let body = Limited::new(response.into_body(), ANSWER_LIMIT)
            .collect()
            .await
            .map_err(|error| self.unavailable(format!("could not be read: {error}")))?;
        Ok((status, body.to_bytes().to_vec()))
    }

    fn unreachable(&self, why: String) -> Error {
        Error::new(
            "unreachable",
            format!("{} at {} did not answer: {why}", self.who, self.url),
        )
    }

    fn unavailable(&self, why: String) -> Error {
        Error::new("unavailable", format!("{} at {} {why}", self.who, self.url))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_url() {
        let up = Upstream::new("http://127.0.0.1:3210/mcp", "x").unwrap();
        assert_eq!(
            (up.authority.as_str(), up.path.as_str()),
            ("127.0.0.1:3210", "/mcp")
        );
        let up = Upstream::new("http://brain.local", "x").unwrap();
        assert_eq!(
            (up.authority.as_str(), up.path.as_str()),
            ("brain.local:80", "/")
        );
        assert!(Upstream::new("https://brain.example/mcp", "x").is_err());
        assert!(Upstream::new("http:///mcp", "x").is_err());
    }

    #[tokio::test]
    async fn one_that_never_answered_says_so_and_where() {
        let address = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap();
        let url = format!("http://{address}/mcp");
        let up = Upstream::new(&url, "the brain's MCP bridge").unwrap();
        let error = up.tools().await.unwrap_err();
        assert_eq!(error.code, "unreachable");
        assert!(
            error
                .message
                .starts_with(&format!("the brain's MCP bridge at {url} did not answer")),
            "{error}"
        );
    }
}
