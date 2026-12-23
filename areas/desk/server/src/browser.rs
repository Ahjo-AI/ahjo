//! The browser's desk: the page a desk opens as, at `/<desk>`, the files it
//! is made of, and what a desk's theme changes of its looks. The page does
//! everything with the same commands as the rest.

use std::path::Path;
use std::sync::{Arc, LazyLock};

use ahjo_core::Error;
use ahjo_desk_contract::DeskLine;
use ahjo_node_kit::{Failure, bytes};
use axum::Router;
use axum::extract::{Path as At, State};
use axum::http::StatusCode;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HeaderMap, HeaderValue, LOCATION,
    REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS,
};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use sha2::{Digest, Sha256};

use crate::settings::Settings;

/// Where the page's own files are, which no desk may be called.
const FILES: &str = "/page";

/// What a desk may not be called: its page would have another's address.
pub(crate) const TAKEN: [&str; 5] = ["api", "apps", "mcp", "page", "ws"];

/// It runs its own script and shows the desk's own pictures, and no other
/// site may show it in a frame.
const MAY: &str = "default-src 'self'; img-src 'self' data: blob:; \
                   style-src 'self' 'unsafe-inline'; object-src 'none'; base-uri 'none'; \
                   form-action 'none'; frame-ancestors 'none'";

const INDEX: &str = include_str!("../web/index.html");
const DESKS: &str = include_str!("../web/desks.html");

macro_rules! files {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_bytes!(concat!("../web/", $name)))),*]
    };
}

const OWN: &[(&str, &[u8])] = files![
    "app.js",
    "style.css",
    "emblem.svg",
    "Caveat.woff2",
    "Caveat-OFL.txt",
];

/// Which build of the page this is: an open one of another loads again.
pub(crate) static BUILD: LazyLock<String> = LazyLock::new(|| {
    let mut all = Sha256::new();
    for (name, content) in OWN {
        all.update(name);
        all.update(content);
    }
    all.update(INDEX);
    let hash = all.finalize();
    hash.iter()
        .take(8)
        .map(|byte| format!("{byte:02x}"))
        .collect()
});

pub(crate) fn routes(settings: Arc<Settings>) -> Router {
    Router::new()
        .route("/", get(desks))
        .route("/{desk}", get(page))
        .route("/ask/{id}", get(ask))
        .route(&format!("{FILES}/{{build}}/{{name}}"), get(own))
        .route(&format!("{FILES}/theme/{{desk}}/{{*name}}"), get(theme))
        .with_state(settings)
}

/// The only desk, or which there are.
async fn desks(State(settings): State<Arc<Settings>>) -> Response {
    let listed = settings.listed(None).unwrap_or_default();
    if let [only] = &*listed
        && let Ok(at) = HeaderValue::from_str(&format!("/{}", only.key))
    {
        return (StatusCode::FOUND, [(LOCATION, at)]).into_response();
    }
    let line = |desk: &DeskLine| {
        let (key, name) = (&desk.key, escaped(&desk.name));
        format!("<li><a href=\"/{key}\">{name}</a></li>")
    };
    let lines: String = listed.iter().map(line).collect();
    html(filled(DESKS, &[("build", &BUILD), ("desks", &lines)]))
}

/// An ask by its number alone, for whoever does not know its desk, such as
/// Swarm: its prefix says which. An unlisted desk's is not told.
async fn ask(State(settings): State<Arc<Settings>>, At(id): At<String>) -> Response {
    let prefix = id.trim_end_matches(|c: char| c.is_ascii_digit());
    let listed = settings.listed(None).unwrap_or_default();
    let desk = (listed.iter()).find(|desk| desk.prefix == prefix && id.len() > prefix.len());
    let at = desk.map(|desk| HeaderValue::from_str(&format!("/{}#{id}", desk.key)));
    match at {
        Some(Ok(at)) => (StatusCode::FOUND, [(LOCATION, at)]).into_response(),
        _ => none(format!("No desk here has an ask {id}")),
    }
}

async fn page(State(settings): State<Arc<Settings>>, At(desk): At<String>) -> Response {
    let Some(desk) = (settings.listed(Some(&desk)).ok()).and_then(|mut found| found.pop()) else {
        return none(format!("There is no desk {desk}"));
    };
    let has_theme = settings.theme_of(&desk.key).is_some();
    let of_theme = |name: &str| format!("{FILES}/theme/{}/{name}", desk.key);
    let has_emblem =
        (settings.theme_of(&desk.key)).is_some_and(|theme| theme.join("emblem.svg").is_file());
    let emblem = match has_emblem {
        true => of_theme("emblem.svg"),
        false => format!("{FILES}/{}/emblem.svg", *BUILD),
    };
    let theme = match has_theme {
        true => format!(
            "<link rel=\"stylesheet\" href=\"{}\">",
            of_theme("style.css")
        ),
        false => String::new(),
    };
    html(filled(
        INDEX,
        &[
            ("build", &BUILD),
            ("desk", &desk.key),
            ("name", &escaped(&desk.name)),
            ("user", &escaped(&settings.user)),
            ("emblem", &emblem),
            ("theme", &theme),
        ],
    ))
}

/// One of the page's own files. Its address names the build, so that it may
/// be kept: one of another build is sent as it is now, and not kept.
async fn own(At((build, name)): At<(String, String)>) -> Response {
    let Some((name, content)) = OWN.iter().find(|(known, _)| *known == name) else {
        return none(format!("The page has no file {name}"));
    };
    let lasts = match build == *BUILD {
        true => "private, max-age=31536000, immutable",
        false => "no-cache",
    };
    (said(bytes::served_type(name), lasts), *content).into_response()
}

/// A file in the folder of a desk's theme: its style sheet, and the fonts and
/// pictures that names.
async fn theme(
    State(settings): State<Arc<Settings>>,
    At((desk, name)): At<(String, String)>,
) -> Response {
    let folder = settings.theme_of(&desk).map(Path::to_owned);
    let missing = format!("The theme of {desk} has no {name}");
    let named = format!("{desk}'s theme: {name}");
    let found = crate::blocking(move || {
        let kind = bytes::served_type(&name);
        let is_look = ["text/css", "font/", "image/"];
        let is_look = is_look.iter().any(|start| kind.starts_with(start));
        let open = || {
            let (file, _) = crate::inside(is_look.then_some(folder)??.as_path(), name.as_ref())?;
            let length = file.metadata().ok()?.len();
            Some((file, length))
        };
        Ok(open().map(|(file, length)| (file, length, kind)))
    });
    match found.await {
        Ok(Some((file, length, kind))) => {
            bytes::answer(file, &named, length, None, said(kind, "no-cache"))
        }
        _ => none(missing),
    }
}

fn none(what: String) -> Response {
    Failure(StatusCode::NOT_FOUND, Error::new("not_found", what)).into_response()
}

fn html(page: String) -> Response {
    (said("text/html; charset=utf-8", "no-cache"), page).into_response()
}

fn said(kind: &'static str, lasts: &'static str) -> HeaderMap {
    let headers = [
        (CONTENT_TYPE, kind),
        (CACHE_CONTROL, lasts),
        (CONTENT_SECURITY_POLICY, MAY),
        (X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (REFERRER_POLICY, "no-referrer"),
    ];
    let headers = headers.map(|(name, value)| (name, HeaderValue::from_static(value)));
    headers.into_iter().collect()
}

/// `page` with each `{{name}}` replaced in one pass: what a value holds is
/// never read as another's place.
fn filled(page: &str, values: &[(&str, &str)]) -> String {
    let mut filled = String::with_capacity(page.len());
    let mut parts = page.split("{{");
    filled.push_str(parts.next().unwrap_or_default());
    for part in parts {
        let (name, rest) = part.split_once("}}").unwrap_or((part, ""));
        let value = values.iter().find(|(known, _)| *known == name);
        filled.push_str(value.map_or("", |(_, value)| value));
        filled.push_str(rest);
    }
    filled
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_filled_once_and_its_values_stay_words() {
        let values = [("name", "{{user}} & <b>"), ("user", "Robin")];
        let values = values.map(|(name, value)| (name, escaped(value)));
        let values: Vec<(&str, &str)> = values.iter().map(|(n, v)| (*n, &**v)).collect();
        let page = filled("<p>{{name}}</p>{{user}}", &values);
        assert_eq!(page, "<p>{{user}} &amp; &lt;b&gt;</p>Robin");
    }
}
