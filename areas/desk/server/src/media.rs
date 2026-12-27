//! What an ask showed: its files arriving, the copies moving to the folder
//! the user keeps them in, and the routes that show them.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ahjo_core::Error;
use ahjo_desk_contract::{
    ATTACHED_PATH, Attachment, Copied, Draft, LARGEST_ATTACHED, MEDIA_PATH, SHOWN_PATH,
};
use ahjo_desk_engine::{Copies, Patient, Store, Waiting, hash};
use ahjo_node_kit::{Failure, bytes};
use axum::body::{Body, Bytes};
use axum::extract::{Path as At, Query, State};
use axum::http::StatusCode;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_DISPOSITION, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HeaderMap,
    HeaderValue, LOCATION, RANGE,
};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use futures_util::StreamExt;
use serde::Deserialize;
use tokio::sync::Notify;

use crate::{blocking, drawn, status};

/// How long a file that arrives may stand still.
const SILENCE: Duration = Duration::from_secs(60);
/// The most one file holds.
const LARGEST: u64 = 4 << 30;
/// How wide a small picture is: sharp on a phone, and a fraction of a full
/// capture.
const SMALL: u32 = 1200;
/// How soon, and how late, copies that wait are tried again.
const SOONEST: Duration = Duration::from_secs(1);
const LATEST: Duration = Duration::from_secs(60);
/// A page runs its own scripts and shows its own files, as nobody: it
/// reaches neither the desk nor another site.
const PAGE: &str = "sandbox allow-scripts; default-src 'self' data: blob:; \
                    style-src 'self' data: 'unsafe-inline'; script-src 'self' 'unsafe-inline'";
/// Anything else opened on its own runs nothing.
const STILL: &str = "sandbox; default-src 'none'; style-src 'unsafe-inline'";

pub(crate) struct Media {
    pub store: Arc<Store>,
    pub copies: Arc<Copies>,
    /// Where small pictures are kept, which may be emptied.
    pub small: PathBuf,
    /// Copies may be waiting to be moved.
    pub came: Notify,
    pub waiting: Mutex<Waiting>,
}

impl Media {
    /// Moves what arrives to the user's folder, as long as it is polled.
    pub async fn keep_moving(self: Arc<Self>) {
        let mut pause = SOONEST;
        loop {
            let copies = self.copies.clone();
            let left = blocking(move || copies.move_waiting()).await;
            let left = left.unwrap_or_else(|error| Waiting {
                copies: 1,
                why: error.message,
            });
            let is_done = left.copies == 0;
            *self.waiting.lock().unwrap_or_else(PoisonError::into_inner) = left;
            if is_done {
                pause = SOONEST;
                self.came.notified().await;
                continue;
            }
            tokio::select! {
                () = tokio::time::sleep(pause) => pause = (pause * 2).min(LATEST),
                () = self.came.notified() => {}
            }
        }
    }

    /// Clears away the copies that came a day ago or more and that no ask or
    /// answer names. The desk does without: what is left is only disk.
    pub fn clear_unnamed(store: &Store, copies: &Copies) {
        match store.clear_unnamed(copies) {
            Ok(0) => {}
            Ok(count) => eprintln!("desk: cleared away {count} files that no ask names"),
            Err(error) => eprintln!("desk: clearing files away: {}", error.message),
        }
    }

    /// What needs the user, a line each.
    pub fn needs(&self) -> Vec<String> {
        let waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        match waiting.copies {
            0 => Vec::new(),
            count => vec![format!(
                "{count} copies of what was shown wait to be moved: {}",
                waiting.why
            )],
        }
    }
}

/// Refuses an ask whose files have not all arrived whole.
pub(crate) fn have_come(copies: &Copies, draft: &Draft) -> Result<(), Error> {
    let files = draft.all_media().flat_map(|media| &media.files);
    came(copies, files, "post it again with desk ask")
}

/// Refuses files that have not all arrived whole, and says what to do `then`.
pub(crate) fn came<'a>(
    copies: &Copies,
    files: impl Iterator<Item = &'a Copied>,
    then: &str,
) -> Result<(), Error> {
    let lacks = |file: &Copied| {
        let why = format!("The desk did not get all of {}: {then}", file.name);
        Error::new("no_copy", why)
    };
    for file in files {
        let (_, copy) = copies
            .find(&file.hash)
            .map_err(|error| match &*error.code {
                "store_failed" => error,
                _ => lacks(file),
            })?;
        let length = copy.metadata().map(|about| about.len());
        if length.ok() != Some(file.size) {
            return Err(lacks(file));
        }
    }
    Ok(())
}

pub(crate) fn routes(media: Arc<Media>) -> Router {
    Router::new()
        .route(&format!("{MEDIA_PATH}/{{hash}}"), put(receive))
        .route(
            &format!("{SHOWN_PATH}/{{desk}}/{{ask}}/{{round}}/{{media}}"),
            get(first),
        )
        .route(
            &format!("{SHOWN_PATH}/{{desk}}/{{ask}}/{{round}}/{{media}}/{{*name}}"),
            get(one),
        )
        .route(ATTACHED_PATH, post(attach))
        .route(&format!("{ATTACHED_PATH}/{{hash}}"), get(attachable))
        .route(
            &format!("{ATTACHED_PATH}/{{desk}}/{{ask}}/{{round}}/{{hash}}"),
            get(attached),
        )
        .with_state(media)
}

struct Refused(Error);

impl From<Error> for Refused {
    fn from(error: Error) -> Refused {
        Refused(error)
    }
}

impl IntoResponse for Refused {
    fn into_response(self) -> Response {
        let status = status(&self.0).unwrap_or(StatusCode::BAD_REQUEST);
        Failure(status, self.0).into_response()
    }
}

/// Keeps a file that is sent, if what comes is what it is named for.
async fn receive(
    State(media): State<Arc<Media>>,
    At(hash): At<String>,
    body: Body,
) -> Result<StatusCode, Refused> {
    let big = "A file of an ask holds 4 GB at most";
    media.keep(Some(hash), body, LARGEST, big).await?;
    Ok(StatusCode::CREATED)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    name: String,
}

/// Keeps a file the user attaches. A browser cannot tell its hash on a plain
/// HTTP address, so it is told it.
async fn attach(
    State(media): State<Arc<Media>>,
    Query(Named { name }): Query<Named>,
    body: Body,
) -> Result<Json<Copied>, Refused> {
    let big = "An attached file holds 25 MB at most";
    let (hash, size) = media.keep(None, body, LARGEST_ATTACHED, big).await?;
    media.came.notify_one();
    Ok(Json(Copied { name, hash, size }))
}

/// A file that came with an answer: a picture is shown, anything else is
/// only downloaded, under the name the page gives it.
async fn attached(
    State(media): State<Arc<Media>>,
    At((desk, id, number, hash)): At<(String, String, i64, String)>,
    headers: HeaderMap,
) -> Result<Response, Refused> {
    let (store, copies) = (media.store.clone(), media.copies.clone());
    let find = move || {
        let ask = store.ask(&desk, &id)?;
        let answer = ask.round(number).and_then(|round| round.answer.as_ref());
        let file = answer.and_then(|answer| answer.attachments.iter().find(|it| it.hash == hash));
        let none = || Error::new("no_copy", format!("{id} round {number} has no such file"));
        let file = file.ok_or_else(none)?;
        Ok((file.name.clone(), copies.find(&hash)?.1))
    };
    let (name, copy) = blocking(find).await?;
    to_whom_attached_it(&name, copy, &headers)
}

/// A file that was sent to go with an answer, by its hash alone: whoever
/// attached it knows it.
async fn attachable(
    State(media): State<Arc<Media>>,
    At(hash): At<String>,
    Query(Named { name }): Query<Named>,
    headers: HeaderMap,
) -> Result<Response, Refused> {
    let copies = media.copies.clone();
    let (_, copy) = blocking(move || copies.find(&hash)).await?;
    to_whom_attached_it(&name, copy, &headers)
}

fn to_whom_attached_it(name: &str, copy: File, headers: &HeaderMap) -> Result<Response, Refused> {
    let kind = bytes::picture_type(name);
    let mut shown = shown(copy, name, kind, STILL, headers.get(RANGE))?;
    if kind == ANY {
        let saved = HeaderValue::from_static("attachment");
        shown.headers_mut().insert(CONTENT_DISPOSITION, saved);
    }
    Ok(shown)
}

/// The type of what is only bytes.
const ANY: &str = "application/octet-stream";

/// What the user attached to an answer, each file under its own name in
/// `folder`, which may be emptied: an agent tells a picture by its name.
pub(crate) fn lay_out(
    copies: &Copies,
    folder: &Path,
    files: &[Copied],
    url: &str,
) -> Result<Vec<Attachment>, Error> {
    let failed = |error: std::io::Error| Error::new("store_failed", error.to_string());
    let lay_out = |file: &Copied| {
        let folder = folder.join(&file.hash);
        let path = folder.join(&file.name);
        let (_, copy) = copies.find(&file.hash)?;
        let laid = File::open(&path).and_then(|mut laid| hash(&mut laid, &mut std::io::sink()));
        // Whoever was told of it may have changed it.
        if laid.ok().as_ref() != Some(&file.hash) {
            std::fs::create_dir_all(&folder).map_err(failed)?;
            let mut part = tempfile::NamedTempFile::new_in(&folder).map_err(failed)?;
            std::io::copy(&mut Patient(copy), &mut part).map_err(failed)?;
            part.persist(&path).map_err(|error| failed(error.error))?;
        }
        Ok(Attachment {
            name: file.name.clone(),
            path: path.display().to_string(),
            url: format!("{url}/{}", file.hash),
        })
    };
    files.iter().map(lay_out).collect()
}

impl Media {
    /// Keeps what comes, at most `most` bytes, and says its hash and size:
    /// `hash`, if who sends it could tell.
    async fn keep(
        &self,
        hash: Option<String>,
        body: Body,
        most: u64,
        big: &str,
    ) -> Result<(String, u64), Error> {
        let (pieces, mut came) = tokio::sync::mpsc::channel::<Bytes>(4);
        let copies = self.copies.clone();
        let (whole, is_whole) = tokio::sync::oneshot::channel::<()>();
        let kept = tokio::spawn(blocking(move || {
            let mut coming = copies.receive(hash.as_deref())?;
            while let Some(piece) = came.blocking_recv() {
                (coming.write_all(&piece))
                    .map_err(|error| Error::new("store_failed", error.to_string()))?;
            }
            match is_whole.blocking_recv() {
                Ok(()) => coming.finish(),
                Err(_) => Err(Error::new("bad_copy", "It did not all come")),
            }
        }));
        let bad = |why: &str| Error::new("bad_copy", why);
        let (mut body, mut size) = (body.into_data_stream(), 0);
        loop {
            let next = tokio::time::timeout(SILENCE, body.next()).await;
            let Some(piece) = next.map_err(|_| bad("Nothing more came"))? else {
                break;
            };
            let piece = piece.map_err(|error| bad(&format!("It did not all come: {error}")))?;
            size += piece.len() as u64;
            if size > most {
                return Err(bad(big));
            }
            // A copy that cannot be written says why itself.
            if pieces.send(piece).await.is_err() {
                break;
            }
        }
        let _ = whole.send(());
        drop(pieces);
        let kept = kept.await;
        let hash =
            kept.unwrap_or_else(|error| Err(Error::new("store_failed", error.to_string())))?;
        Ok((hash, size))
    }
}

/// Which of an ask's pictures: the desk, the ask, its round, the picture.
type Which = (String, String, i64, String);

impl Media {
    /// The files of the picture, and the copy, open, of the one called
    /// `name`: the one to show when left out.
    async fn find(
        &self,
        (desk, id, number, media): Which,
        name: Option<String>,
    ) -> Result<(Vec<Copied>, Copied, File), Error> {
        let (store, copies) = (self.store.clone(), self.copies.clone());
        let found = move || {
            let none = |what: String| Error::new("no_copy", what);
            let ask = store.ask(&desk, &id)?;
            let round = (ask.round(number))
                .ok_or_else(|| Error::new("unknown_ask", format!("{id} has no round {number}")))?;
            let shown = (round.posted.all_media()).find(|shown| shown.id == media);
            let files = shown.map(|shown| shown.files.clone()).unwrap_or_default();
            let file = match &name {
                Some(name) => files.iter().find(|file| file.name == *name),
                None => files.first(),
            };
            let file = file.cloned().ok_or_else(|| {
                let name = name.as_deref().unwrap_or(&media);
                none(format!("{id} round {number} has no copy of {name}"))
            })?;
            let (_, copy) = copies.find(&file.hash)?;
            Ok((files, file, copy))
        };
        blocking(found).await
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Asked {
    /// A small picture of it is enough.
    #[serde(default)]
    small: bool,
}

/// Where the first file of a picture is, under its name so that a page finds
/// what is beside it; or a small picture of it.
async fn first(
    State(media): State<Arc<Media>>,
    At(which): At<Which>,
    Query(asked): Query<Asked>,
) -> Result<Response, Refused> {
    let at = format!(
        "{SHOWN_PATH}/{}/{}/{}/{}",
        which.0, which.1, which.2, which.3
    );
    let (_, file, copy) = media.find(which, None).await?;
    if asked.small && bytes::picture_type(&file.name) != ANY {
        let small = media.small.join(format!("{}.jpg", file.hash));
        let made = small.clone();
        let made = blocking(move || match made.exists() {
            true => Ok(()),
            false => drawn::small(copy, SMALL, &made),
        });
        // What cannot be made smaller is shown as it is.
        if made.await.is_ok()
            && let Ok(small) = File::open(small)
        {
            return shown(small, &file.name, "image/jpeg", STILL, None);
        }
    }
    let at = format!("{at}/{}", in_path(&file.name));
    let at =
        HeaderValue::from_str(&at).map_err(|error| Error::new("no_copy", error.to_string()))?;
    Ok((StatusCode::FOUND, [(LOCATION, at)]).into_response())
}

/// One file of a picture.
async fn one(
    State(media): State<Arc<Media>>,
    At((desk, ask, round, id, name)): At<(String, String, i64, String, String)>,
    headers: HeaderMap,
) -> Result<Response, Refused> {
    let (files, file, copy) = media.find((desk, ask, round, id), Some(name)).await?;
    let kind = bytes::served_type(&file.name);
    let is_page = kind.starts_with("text/html");
    let has_fonts = (is_page || kind.starts_with("text/css")) && files.len() > 1;
    if has_fonts && file.size <= LARGEST_WRITTEN {
        let copies = media.copies.clone();
        let text = blocking(move || with_fonts(copy, &file.name, &files, &copies)).await?;
        return Ok((said(kind, if is_page { PAGE } else { STILL }), text).into_response());
    }
    shown(
        copy,
        &file.name,
        kind,
        if is_page { PAGE } else { STILL },
        headers.get(RANGE),
    )
}

/// What a file is and may do. A round never changes, so neither does it.
fn said(kind: &'static str, may: &'static str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
    headers.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static(may));
    let lasts = "private, max-age=31536000, immutable";
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(lasts));
    headers
}

fn shown(
    file: File,
    name: &str,
    kind: &'static str,
    may: &'static str,
    asked: Option<&HeaderValue>,
) -> Result<Response, Refused> {
    let about = file
        .metadata()
        .map_err(|error| Error::new("store_failed", error.to_string()))?;
    Ok(bytes::answer(
        file,
        name,
        about.len(),
        asked,
        said(kind, may),
    ))
}

/// A file's name as it stands in an address.
pub(crate) fn in_path(name: &str) -> String {
    let parts: Vec<String> = name.split('/').map(in_address).collect();
    parts.join("/")
}

/// A part of one, between two slashes.
fn in_address(name: &str) -> String {
    let one = |byte: u8| match byte {
        b'-' | b'_' | b'.' | b'~' => char::from(byte).to_string(),
        _ if byte.is_ascii_alphanumeric() => char::from(byte).to_string(),
        _ => format!("%{byte:02X}"),
    };
    name.bytes().map(one).collect()
}

/// The most bytes a page or style sheet is written anew in; a font that would
/// take it past that stays a name.
const LARGEST_WRITTEN: u64 = 100_000_000;

/// The page or style sheet called `name` with the fonts that came with it
/// written into it. A browser refuses a sandboxed page a font from a file,
/// and allowing it would let any other site's page read the desk's files.
fn with_fonts(copy: File, name: &str, files: &[Copied], copies: &Copies) -> Result<Vec<u8>, Error> {
    let failed = |error: std::io::Error| Error::new("store_failed", error.to_string());
    let text = match String::from_utf8(whole(copy).map_err(failed)?) {
        Ok(text) => text,
        Err(other) => return Ok(other.into_bytes()),
    };
    let mut written = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(at) = rest.find("url(") {
        let (before, named) = rest.split_at(at + 4);
        written.push_str(before);
        let end = named.find(')').unwrap_or(0);
        let quoted = named[..end].trim().trim_matches(['"', '\'']);
        let font = beside(name, quoted)
            .and_then(|font| {
                files.iter().find(|file| {
                    // As it is, or as an address has it.
                    file.name == font || in_path(&file.name) == font
                })
            })
            .filter(|file| bytes::served_type(&file.name).starts_with("font/"))
            .filter(|font| {
                let others = (written.len() + named.len()) as u64;
                others + font.size.div_ceil(3) * 4 <= LARGEST_WRITTEN
            });
        if let Some(font) = font {
            let bytes = whole(copies.find(&font.hash)?.1).map_err(failed)?;
            let kind = bytes::served_type(&font.name);
            let coded = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes);
            written.push_str(&format!("data:{kind};base64,{coded}"));
        } else {
            written.push_str(&named[..end]);
        }
        rest = &named[end..];
    }
    written.push_str(rest);
    Ok(written.into_bytes())
}

fn whole(file: File) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    Patient(file).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// The file `reference` names in the file called `name`, beside it.
fn beside(name: &str, reference: &str) -> Option<String> {
    let reference = reference.split(['?', '#']).next()?;
    if reference.is_empty() || reference.starts_with('/') || reference.contains(':') {
        return None;
    }
    let folder = name.rsplit_once('/').map_or("", |(folder, _)| folder);
    let mut parts: Vec<&str> = folder.split('/').filter(|part| !part.is_empty()).collect();
    for part in reference.split('/') {
        match part {
            "." | "" => {}
            ".." => drop(parts.pop()?),
            _ => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::beside;

    #[test]
    fn a_file_is_named_from_the_one_that_names_it() {
        for (name, reference, found) in [
            ("index.html", "fonts/a.woff2", Some("fonts/a.woff2")),
            (
                "css/look.css",
                "../fonts/a.woff2?v=1#x",
                Some("fonts/a.woff2"),
            ),
            ("css/look.css", "./a.ttf", Some("css/a.ttf")),
            ("index.html", "../a.ttf", None),
            ("index.html", "/a.ttf", None),
            ("index.html", "data:font/ttf;base64,AA", None),
            ("index.html", "https://example.com/a.ttf", None),
        ] {
            assert_eq!(
                beside(name, reference).as_deref(),
                found,
                "{name} {reference}"
            );
        }
    }
}
