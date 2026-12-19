//! The program before Ahjo Desk had its own server (`/srv/desk/server.py`),
//! one for each desk: `/api/desks` for the other desks on its host,
//! `/api/asks` for the asks, `/media/` and `/thumb/` for what they show and
//! `/api/asks/<id>/…` for what he does. It goes once no desk is on it.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use ahjo_app_kit::Error;
use ahjo_app_kit::link::http;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use super::{
    DESK, Listed, Unread, WorldGiven, behind_a_proxy, json, no_answer, request, unreadable,
};
use crate::model::Ask;

/// Every ask of the desk at `base`; none when what answers has no such
/// list.
pub async fn asks(base: String) -> Result<Option<Vec<Ask>>, Unread> {
    let (status, bytes) = http::send(
        &base,
        "GET",
        "/api/asks",
        &[],
        None,
        Duration::from_secs(10),
    )
    .await
    .map_err(|e| Unread::Away(no_answer(DESK, &e)))?;
    if let Some(away) = behind_a_proxy(status) {
        return Err(Unread::Away(away));
    }
    if status == 404 {
        return Ok(None);
    }
    if !(200..300).contains(&status) {
        let refused = Error::new("refused", http::error_text(status, &bytes));
        return Err(Unread::Wrong(refused));
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|e| Unread::Wrong(unreadable(DESK, "asks", e)))
}

pub async fn desks(base: String) -> Result<Vec<Listed>, Error> {
    let bytes = request(
        DESK,
        &base,
        "GET",
        "/api/desks",
        None,
        Duration::from_secs(10),
    )
    .await?;
    serde_json::from_slice(&bytes).map_err(|e| unreadable(DESK, "list of desks", e))
}

/// The desk's world. A desk older than worlds answers 404: it has none.
pub async fn world(base: String) -> Result<WorldGiven, Error> {
    let (status, bytes) = http::send(
        &base,
        "GET",
        "/api/world",
        &[],
        None,
        Duration::from_secs(10),
    )
    .await
    .map_err(|e| no_answer(DESK, &e))?;
    match status {
        404 => Ok(WorldGiven::default()),
        200..300 => serde_json::from_slice(&bytes).map_err(|e| unreadable(DESK, "world", e)),
        _ => Err(Error::new("refused", http::error_text(status, &bytes))),
    }
}

/// Done on a hands job: the desk runs its check on `out/`; a pass
/// answers the ask, and the change feed says how it came out.
pub async fn done(base: String, id: String, round: u32, words: String) -> Result<(), Error> {
    let body = serde_json::json!({"round": round, "comment": words});
    request(
        DESK,
        &base,
        "POST",
        &format!("/api/asks/{id}/done"),
        Some(json(&body)),
        Duration::from_secs(20),
    )
    .await
    .map(|_| ())
}

/// Pictures use the original endpoint. Other files carry their UTF-8 name
/// as hex so no filename can change HTTP header boundaries.
pub async fn attach(
    base: String,
    id: String,
    bytes: Vec<u8>,
    name: Option<String>,
) -> Result<crate::model::Attached, Error> {
    use std::fmt::Write;
    let mut encoded = String::new();
    let mut headers = vec![];
    let endpoint = if let Some(name) = name {
        for byte in name.bytes() {
            write!(encoded, "{byte:02x}").expect("writing a string");
        }
        headers.push(("X-File-Name-Hex", encoded.as_str()));
        "files"
    } else {
        "attachments"
    };
    let (status, body) = http::send(
        &base,
        "POST",
        &format!("/api/asks/{id}/{endpoint}"),
        &headers,
        Some(("application/octet-stream", &bytes)),
        Duration::from_secs(60),
    )
    .await
    .map_err(|e| no_answer(DESK, &e))?;
    match status {
        200..=299 => serde_json::from_slice(&body).map_err(|e| unreadable(DESK, "answer", e)),
        // A desk server from before pictures: it says so in its own way.
        404 => Err(Error::new(
            "no_pictures",
            "this desk needs restarting before it can take this file",
        )),
        s => Err(Error::new("refused", http::error_text(s, &body))),
    }
}

/// Ties an ask to `session`: the one its agent works in now. The desk
/// answers with the ask as it now is.
pub async fn tie(base: String, id: String, session: String) -> Result<Ask, Error> {
    let body = json(&serde_json::json!({"session": session}));
    let bytes = request(
        DESK,
        &base,
        "POST",
        &format!("/api/asks/{id}/session"),
        Some(body),
        Duration::from_secs(15),
    )
    .await?;
    serde_json::from_slice(&bytes).map_err(|e| unreadable(DESK, "answer", e))
}

/// Puts his marks on an ask (the whole list), refused when the ask moved
/// on since `revision`.
pub async fn save_marks(
    base: String,
    id: String,
    marks: &[crate::model::Mark],
    revision: u64,
) -> Result<Ask, Error> {
    let body = json(&serde_json::json!({"marks": marks, "revision": revision}));
    let bytes = request(
        DESK,
        &base,
        "POST",
        &format!("/api/asks/{id}/marks"),
        Some(body),
        Duration::from_secs(15),
    )
    .await?;
    serde_json::from_slice(&bytes).map_err(|e| unreadable(DESK, "answer", e))
}

pub fn media_url(base: &str, ask: &str, round: u32, media: &str, small: bool) -> String {
    let kind = if small { "thumb" } else { "media" };
    format!("{base}/{kind}/{ask}/r{round}/{media}")
}

/// Answers an ask; the desk answers with the ask as it now is.
pub async fn answer(base: String, id: String, payload: serde_json::Value) -> Result<Ask, Error> {
    let body = json(&payload);
    let bytes = request(
        DESK,
        &base,
        "POST",
        &format!("/api/asks/{id}/answer"),
        Some(body),
        Duration::from_secs(15),
    )
    .await?;
    serde_json::from_slice(&bytes).map_err(|e| unreadable(DESK, "answer", e))
}

/// Drops an open ask: it leaves his list, with `comment` when he wrote
/// one. The desk tells no session and writes no Bead comment.
pub async fn drop_ask(base: String, id: String, comment: String) -> Result<Ask, Error> {
    let payload = if comment.is_empty() {
        serde_json::json!({})
    } else {
        serde_json::json!({ "comment": comment })
    };
    let bytes = request(
        DESK,
        &base,
        "POST",
        &format!("/api/asks/{id}/drop"),
        Some(json(&payload)),
        Duration::from_secs(15),
    )
    .await?;
    serde_json::from_slice(&bytes).map_err(|e| unreadable(DESK, "drop", e))
}

/// Follows a desk's `/events` while `live` holds `generation`: each change
/// it reports calls `changed`. The server ends a stream after a minute;
/// it is opened again until the generation moves on.
pub async fn follow(
    base: String,
    live: Arc<AtomicU64>,
    generation: u64,
    changed: impl Fn() + Send + 'static,
) {
    let host = base
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string();
    while live.load(Ordering::Relaxed) == generation {
        let stream = async {
            let mut s = tokio::net::TcpStream::connect(&host).await.ok()?;
            let req = format!(
                "GET /events HTTP/1.1\r\nHost: {host}\r\nAccept: text/event-stream\r\n\r\n"
            );
            s.write_all(req.as_bytes()).await.ok()?;
            let mut lines = BufReader::new(s).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if live.load(Ordering::Relaxed) != generation {
                    return Some(());
                }
                if line.starts_with("event: change") {
                    changed();
                }
            }
            Some(())
        };
        if stream.await.is_none() {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }
}
