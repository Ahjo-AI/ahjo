//! Command transports on the node's own port. Apps post a typed argument
//! object to `/api/call/{command}`. MCP takes one JSON-RPC
//! message per POST to `/mcp` (every area) or `/mcp/<area>[,<area>...]`,
//! answered with JSON. The server opens no streams of its own, so GET is
//! refused, as the transport allows.

use std::net::SocketAddr;
use std::sync::Arc;

use ahjo_core::Error;
use axum::body::Body;
use axum::extract::{ConnectInfo, Path, Request, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use serde_json::Value;

use super::rpc::{self, Caller};
use super::{Mcp, Reach, call_log};
use crate::Failure;
use crate::from::Session;
use crate::product;

/// The path every area's tools answer on; one area's are under it.
pub const PATH: &str = "/mcp";

/// The largest MCP message taken: the longest send (4 MiB, the terminals
/// contract's `MAX_SEND`) with room for JSON's escapes.
const MAX_MESSAGE: usize = 16 << 20;

/// Typed HTTP arguments (`/api/call`) have the same budget as MCP's.
const MAX_COMMAND_ARGS: usize = MAX_MESSAGE;

pub(super) fn routes(mcp: Arc<Mcp>) -> Router {
    Router::new()
        .route(PATH, post(every).get(no_stream).delete(no_stream))
        .route(
            &format!("{PATH}/{{areas}}"),
            post(some).get(no_stream).delete(no_stream),
        )
        .route("/api/call/{command}", post(call))
        .with_state(mcp)
}

/// The connectors' door (`[node] connectors`): the tool sets and nothing
/// else, each call marked as come through it.
pub(super) fn connector_routes(mcp: Arc<Mcp>) -> Router {
    Router::new()
        .route(
            &format!("{PATH}/{{set}}"),
            post(connector).get(no_stream).delete(no_stream),
        )
        .with_state(mcp)
}

async fn every(State(mcp): State<Arc<Mcp>>, request: Request) -> Response {
    let reach = mcp.everything();
    message(&mcp, &reach, false, request).await
}

async fn some(
    State(mcp): State<Arc<Mcp>>,
    Path(areas): Path<String>,
    request: Request,
) -> Response {
    match mcp.reach(&areas) {
        Ok(reach) => message(&mcp, &reach, false, request).await,
        Err(why) => (StatusCode::NOT_FOUND, why).into_response(),
    }
}

/// A message through the connectors' door is answered on a task of its own:
/// a chat that leaves before the answer stops neither its call nor the
/// call's line in the record, which is written when the answer is ready.
async fn connector(
    State(mcp): State<Arc<Mcp>>,
    Path(set): Path<String>,
    request: Request,
) -> Response {
    match mcp.reach_at(&set, true) {
        Ok(reach @ Reach::Set(_)) => {
            tokio::spawn(async move { message(&mcp, &reach, true, request).await })
                .await
                .unwrap_or_else(|error| {
                    eprintln!("ahjo: a connector's call stopped: {error}");
                    StatusCode::INTERNAL_SERVER_ERROR.into_response()
                })
        }
        // Nothing but a tool set answers here, and nothing says what does.
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn message(mcp: &Mcp, reach: &Reach, connector: bool, request: Request) -> Response {
    let (mut parts, body) = request.into_parts();
    let is_test = connector && mcp.take_test_proof(&mut parts.headers);
    let Ok(body) = axum::body::to_bytes(body, MAX_MESSAGE).await else {
        return (StatusCode::PAYLOAD_TOO_LARGE, "the message is too large").into_response();
    };
    answer(mcp, reach, (connector, is_test), &parts, &body).await
}

/// Answers one message, whose request `parts` are the rest of: whether it
/// came through the connectors' door, and whether a test sent it.
pub(super) async fn answer(
    mcp: &Mcp,
    reach: &Reach,
    (connector, is_test): (bool, bool),
    parts: &Parts,
    body: &[u8],
) -> Response {
    let mut caller = Caller {
        set: mcp.set_name(reach).map(str::to_owned),
        connector,
        is_test,
        context: connector.then(|| context(parts, body)),
        ..caller(parts, "mcp")
    };
    if connector && matches!(mcp.server, super::Server::Product { .. }) {
        // What a chat says it is may be anything, and is not for the log:
        // its token says who it is.
        caller.who = peer_of(parts).map_or_else(|| "?".to_owned(), |peer| peer.to_string());
    }
    if connector && !is_test {
        mcp.arrived(reach, &caller.who, &parts.headers);
    }
    let said = rpc::Said {
        protocol: said(&parts.headers, "mcp-protocol-version"),
        method: said(&parts.headers, "mcp-method"),
        name: said(&parts.headers, "mcp-name"),
    };
    let answer = match crate::json::unique(body) {
        Ok(message) => rpc::answer(mcp, reach, &caller, &message, &said).await,
        Err(error) => Some(rpc::Answered {
            body: rpc::unreadable(&error),
            status: 200,
        }),
    };
    match answer {
        Some(answer) => {
            let body = answer.body.to_string();
            mcp.answered(&caller, body.len());
            (
                StatusCode::from_u16(answer.status).unwrap_or(StatusCode::OK),
                [(header::CONTENT_TYPE, "application/json")],
                Body::from(body),
            )
                .into_response()
        }
        None => StatusCode::ACCEPTED.into_response(),
    }
}

async fn call(State(mcp): State<Arc<Mcp>>, Path(name): Path<String>, request: Request) -> Response {
    // A product's command may be of another release than this server, and
    // acts on a refusal only when it is told that nothing was done.
    let is_products = request.headers().contains_key(product::SERVER);
    match run(&mcp, &name, request, is_products).await {
        Ok(answer) => Json(answer).into_response(),
        Err(Refused { failure, taken }) if taken || !is_products => failure.into_response(),
        Err(Refused { failure, .. }) => {
            ([(product::NOT_TAKEN, "1")], failure.into_response()).into_response()
        }
    }
}

struct Refused {
    failure: Failure,
    /// The command was run, or may have been.
    taken: bool,
}

async fn run(
    mcp: &Arc<Mcp>,
    name: &str,
    request: Request,
    is_products: bool,
) -> Result<Value, Refused> {
    let not_taken = |status, error| Refused {
        failure: Failure(status, error),
        taken: false,
    };
    let (parts, body) = request.into_parts();
    let caller = caller(&parts, "api");
    // Swarm's app calls so too, and its text is the user's.
    let sender = (is_products.then(|| Session::of_header(&parts.headers))).flatten();
    let reach = mcp.everything();
    let untooled = || mcp.untooled.iter().find(|command| command.name == name);
    let Some(command) = mcp.command(&reach, name).or_else(untooled) else {
        call_log::record(
            mcp.server.name(),
            &caller,
            "<unknown>",
            mcp.node.as_str(),
            "unknown",
        );
        return Err(match mcp.closed(&reach, name) {
            Some(closed) => not_taken(StatusCode::SERVICE_UNAVAILABLE, closed),
            None => not_taken(
                StatusCode::NOT_FOUND,
                Error::new("unknown_command", format!("Unknown command: {name}")),
            ),
        });
    };
    let body = axum::body::to_bytes(body, MAX_COMMAND_ARGS)
        .await
        .map_err(|_| {
            not_taken(
                StatusCode::PAYLOAD_TOO_LARGE,
                Error::new("too_large", "the command arguments are too large"),
            )
        })?;
    let args = crate::json::unique(&body).map_err(|error| {
        not_taken(
            StatusCode::BAD_REQUEST,
            Error::new(
                "invalid_argument",
                format!("the command arguments do not read as JSON: {error}"),
            ),
        )
    })?;
    if is_products {
        (command.understands)(&args).map_err(|error| not_taken(status(&error), error))?;
    }
    mcp.invoke(&caller, sender, command.name, command, args)
        .await
        .map_err(|error| {
            let status = (command.error_status)(&error).unwrap_or_else(|| status(&error));
            Refused {
                failure: Failure(status, error),
                taken: true,
            }
        })
}

/// The tool that the message `body` calls, if it calls one.
pub(crate) fn called(body: &[u8]) -> Option<String> {
    let message: Value = serde_json::from_slice(body).ok()?;
    let is_call = message["method"] == "tools/call";
    is_call.then(|| {
        message["params"]["name"]
            .as_str()
            .unwrap_or_default()
            .to_owned()
    })
}

/// Statuses for error codes shared by areas. A command can supply the status
/// for its own codes.
pub(crate) fn status(error: &Error) -> StatusCode {
    match error.code.as_str() {
        "bad_request" | "invalid_argument" => StatusCode::BAD_REQUEST,
        "forbidden" | "permission_denied" => StatusCode::FORBIDDEN,
        "not_found" | "unknown_section" | "no_page" => StatusCode::NOT_FOUND,
        "conflict" | "already_exists" => StatusCode::CONFLICT,
        "unknown_node" => StatusCode::MISDIRECTED_REQUEST,
        "too_large" => StatusCode::PAYLOAD_TOO_LARGE,
        "unavailable" | "no_app" | "no_server" => StatusCode::SERVICE_UNAVAILABLE,
        "timeout" => StatusCode::GATEWAY_TIMEOUT,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    }
}

fn peer_of(parts: &Parts) -> Option<SocketAddr> {
    let info = parts.extensions.get::<ConnectInfo<SocketAddr>>();
    info.map(|info| info.0)
}

fn caller(parts: &Parts, transport: &'static str) -> Caller {
    Caller {
        who: who(peer_of(parts), &parts.headers),
        transport,
        set: None,
        connector: false,
        is_test: false,
        context: None,
        kept: Default::default(),
    }
}

/// What a connector's message says of where it comes from: the address it
/// came from, its User-Agent, the Cloudflare Access user, its MCP session
/// and the message's `_meta`, each `null` when it is not there.
fn context(parts: &Parts, body: &[u8]) -> serde_json::Value {
    let header = |name| {
        parts
            .headers
            .get(name)
            .and_then(|value| value.to_str().ok())
    };
    let meta = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|message| message.pointer("/params/_meta").cloned());
    let peer = parts
        .extensions
        .get::<ConnectInfo<SocketAddr>>()
        .map(|info| info.0.to_string());
    serde_json::json!({
        "peer": peer,
        "agent": header("user-agent"),
        "access_user": header("cf-access-authenticated-user-email"),
        "session": header("mcp-session-id"),
        "meta": meta,
    })
}

/// A header's plain text. A value in the `=?base64?...?=` form MCP uses
/// for text that is not plain ASCII is left unchecked, as a missing one is.
fn said(headers: &HeaderMap, name: &str) -> Option<String> {
    let value = headers.get(name)?.to_str().ok()?.trim();
    (!value.starts_with("=?base64?")).then(|| value.to_owned())
}

async fn no_stream() -> Response {
    (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "POST")]).into_response()
}

/// The caller as the call log names it: its address and what it says it is.
fn who(peer: Option<SocketAddr>, headers: &HeaderMap) -> String {
    let peer = peer.map_or_else(|| "?".to_owned(), |peer| peer.to_string());
    match headers
        .get(header::USER_AGENT)
        .and_then(|ua| ua.to_str().ok())
    {
        Some(agent) => format!("{peer} {agent}"),
        None => peer,
    }
}
