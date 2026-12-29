//! Ahjo Swarm's node, for a device that reaches the brain through it: the node
//! asks the brain's own server. It cannot tell how pages changed in some days,
//! nor of pushes.

use ahjo_app_kit::Error;
use ahjo_app_kit::link::http;
use ahjo_app_kit::link::server::{NOT_RUNNING, OLDER, Product, host, refused};
use ahjo_brain_contract::commands::{
    BrainListDays, BrainListFiled, BrainRead, BrainSearch, BrainSync, BrainWrite,
};
use ahjo_brain_contract::pages::{DaysListed, FiledListed, PageMark, PagesSynced};
use ahjo_brain_contract::{CHECK_REFUSED, CONFLICT, NO_SERVER, TypedCommand};
use serde::Deserialize;
use std::time::Duration;

use super::{Hit, NotWritten, Over, Shown, Written, is_gone};

pub const NODE: Product = Product {
    name: "swarm",
    title: "Ahjo Swarm",
    who: "Ahjo Swarm's node",
    unsure: super::ahjo::BRAIN.unsure,
};
/// A search and a page are read at once; a write runs the brain's check and
/// commits, which may take two minutes.
const WAIT: Duration = Duration::from_secs(15);
const WRITING: Duration = Duration::from_secs(130);

/// Whether Swarm's node is at `url`, where something answered that is no
/// Ahjo Brain.
pub async fn is_node(url: &str) -> Result<bool, Error> {
    #[derive(Deserialize)]
    struct Health {
        status: String,
        product: Option<String>,
    }
    let (status, bytes) = http::send(url, "GET", "/api/health", &[], None, WAIT)
        .await
        .map_err(|e| NODE.no_answer(&e))?;
    let health = serde_json::from_slice::<Health>(&bytes).ok();
    Ok(status == 200
        && health.is_some_and(|it| {
            it.status == "ok" && it.product.is_none_or(|product| product == NODE.name)
        }))
}

async fn call<C: TypedCommand>(url: &str, request: &C) -> Result<C::Output, Error> {
    let body = serde_json::to_vec(request).map_err(|e| odd(&e))?;
    let within = match C::NAME {
        BrainWrite::NAME => WRITING,
        _ => C::TIMEOUT.unwrap_or(WAIT),
    };
    let (path, body) = (
        format!("/api/call/{}", C::NAME),
        ("application/json", body.as_slice()),
    );
    let (status, bytes) = http::send(url, "POST", &path, &[], Some(body), within)
        .await
        .map_err(|e| NODE.no_answer(&e))?;
    if let Some(away) = NODE.behind_a_proxy(status, &bytes) {
        return Err(away);
    }
    if status == 200 {
        return serde_json::from_slice(&bytes).map_err(|e| odd(&e));
    }
    Err(told(url, refused(status, &bytes)))
}

/// What the node at `url` refused with, as this app knows it.
fn told(url: &str, error: Error) -> Error {
    match error.code.as_str() {
        // The node answers, and the brain's own server behind it does not.
        NO_SERVER => Error::new(NOT_RUNNING, error.message),
        "unknown_command" => {
            let host = host(url);
            let why =
                format!("Ahjo Swarm's node on {host} is older than this app; update Ahjo there");
            Error::new("older_server", why)
        }
        _ => error,
    }
}

fn odd(e: &serde_json::Error) -> Error {
    let why = format!("Ahjo Swarm's node answered what does not read: {e}");
    Error::new("answer_unreadable", why)
}

pub async fn synced(url: &str, after: PageMark) -> Result<PagesSynced, Error> {
    call(url, &BrainSync { after }).await
}

pub async fn search(url: &str, words: &str) -> Result<Vec<Hit>, Error> {
    let query = words.to_owned();
    let found = call(url, &BrainSearch { query }).await?.results.into_iter();
    Ok(found
        .map(|it| Hit {
            path: it.path,
            snippet: it.snippet,
            is_weak: it.is_weak,
        })
        .collect())
}

pub async fn show(url: &str, path: &str) -> Result<Shown, Error> {
    let path = path.to_owned();
    let page = call(url, &BrainRead { path }).await?.page;
    let links = (page.links.iter())
        .filter_map(|link| Some((link.target.clone(), link.page.as_ref()?.path.clone())));
    Ok(Shown {
        text: page.text(),
        front_lines: page.front.split_inclusive('\n').count(),
        // It writes a page from the newest commit of it.
        version: (page.history.first()).map_or_else(String::new, |commit| commit.hash.clone()),
        links: links.collect(),
        path: page.path,
        file: page.file,
    })
}

pub async fn write(
    url: &str,
    path: &str,
    text: &str,
    message: &str,
    over: Over,
) -> Result<Written, NotWritten> {
    // The node names no version for a page that somebody changed as it wrote.
    if over == Over::Version(String::new()) && is_other(url, path, &over).await? {
        return Err(NotWritten::Changed);
    }
    let (new, base) = match &over {
        Over::Nothing => (Some(true), None),
        Over::Version(version) => (None, Some(version.clone())),
    };
    let asked = BrainWrite {
        path: path.to_owned(),
        text: text.to_owned(),
        summary: Some(message.to_owned()),
        base,
        new,
        replace: None,
    };
    let saved = match call(url, &asked).await {
        Ok(saved) => saved,
        Err(e) if (e.code == CONFLICT || is_gone(&e)) && is_other(url, path, &over).await? => {
            return Err(NotWritten::Changed);
        }
        Err(e) => {
            let why = match e.code == CHECK_REFUSED {
                true => format!("The brain's check found: {}", e.message),
                false => e.message,
            };
            return Err(NotWritten::Refused(Error::new(e.code, why)));
        }
    };
    Ok(Written {
        path: saved.path,
        version: saved.commit.hash.clone(),
        commit: saved.committed.then_some(saved.commit.hash),
    })
}

/// Whether the page at `path` is another than `over`. The node says that there
/// is a conflict for other reasons too, such as an agent's change of the page
/// that is not committed yet.
async fn is_other(url: &str, path: &str, over: &Over) -> Result<bool, NotWritten> {
    match (show(url, path).await, over) {
        (Ok(_), Over::Nothing) => Ok(true),
        (Ok(now), Over::Version(version)) => Ok(now.version != *version),
        (Err(e), over) if is_gone(&e) => Ok(*over != Over::Nothing),
        (Err(e), _) => Err(NotWritten::Refused(e)),
    }
}

pub async fn days(url: &str) -> Result<DaysListed, Error> {
    call(url, &BrainListDays {}).await
}

/// A node never could tell what came of the pages in some days.
pub fn no_spans(url: &str) -> Error {
    let host = host(url);
    let why = format!(
        "the brain on {host} is read through Ahjo Swarm's node, which does not tell how pages changed"
    );
    Error::new(OLDER, why)
}

pub async fn filed(url: &str) -> Result<FiledListed, Error> {
    call(url, &BrainListFiled {}).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_app_kit::link::server::is_away;

    #[test]
    fn a_brain_behind_a_node_can_be_away() {
        let told = |code: &str| told("http://boat:7317", Error::new(code, "why"));
        let away = told(NO_SERVER);
        assert!(is_away(&away) && away.message == "why", "{away:?}");
        assert!(!is_away(&told("unavailable")) && !is_away(&told("unknown_command")));
    }
}
