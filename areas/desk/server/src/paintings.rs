//! The paintings of a desk's world, each as the JPEG the app shows, and
//! the clips of its stage as they are.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use ahjo_core::Error;
use ahjo_desk_contract::{LOOPS, PAINTING_PATH};
use ahjo_node_kit::{Failure, bytes};
use axum::Router;
use axum::extract::{Path as At, State};
use axum::http::StatusCode;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, HeaderMap, HeaderValue};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use sha2::{Digest, Sha256};

use crate::settings::Settings;
use crate::{blocking, drawn, inside};

/// How wide one is at most: sharp behind the stage, and a fraction of what
/// it was painted at.
const WIDE: u32 = 1200;

#[derive(Clone)]
struct Paintings {
    settings: Arc<Settings>,
    /// Where they are kept as JPEGs, which may be emptied.
    made: Arc<Path>,
}

pub(crate) fn routes(settings: Arc<Settings>, made: &Path) -> Router {
    Router::new()
        .route(&format!("{PAINTING_PATH}/{{desk}}/{{place}}"), get(shown))
        .with_state(Paintings {
            settings,
            made: made.into(),
        })
}

async fn shown(
    State(paintings): State<Paintings>,
    At((desk, place)): At<(String, String)>,
) -> Response {
    let name = format!("{desk}'s painting for {place}");
    let kind = match LOOPS.contains(&place.as_str()) {
        true => "video/mp4",
        false => "image/jpeg",
    };
    let found = blocking(move || paintings.find(&desk, &place)).await;
    match found {
        Ok((file, length)) => {
            let headers: HeaderMap = [
                (CONTENT_TYPE, HeaderValue::from_static(kind)),
                (CACHE_CONTROL, HeaderValue::from_static("no-cache")),
            ]
            .into_iter()
            .collect();
            bytes::answer(file, &name, length, None, headers)
        }
        Err(error) => Failure(StatusCode::NOT_FOUND, error).into_response(),
    }
}

impl Paintings {
    /// The JPEG of a desk's painting for `place`, made anew when its file
    /// has changed, or its clip as it is, and how long that is.
    fn find(&self, desk: &str, place: &str) -> Result<(std::fs::File, u64), Error> {
        let none = |why: String| Error::new("no_painting", why);
        let (work, name) = (self.settings.painting_of(desk, place))
            .ok_or_else(|| none(format!("The desk {desk} has no painting for {place}")))?;
        let gone = || {
            none(format!(
                "{} is no file in {}",
                name.display(),
                work.display()
            ))
        };
        let (file, path) = inside(work, name).ok_or_else(gone)?;
        let failed = |error: std::io::Error| none(format!("{}: {error}", path.display()));
        if LOOPS.contains(&place) {
            let length = file.metadata().map_err(failed)?.len();
            return Ok((file, length));
        }
        let made = self.made.join(made_name(&path, &file).map_err(failed)?);
        if !made.exists() {
            drawn::small(file, WIDE, &made)?;
        }
        let jpeg = std::fs::File::open(&made).map_err(failed)?;
        let length = jpeg.metadata().map_err(failed)?.len();
        Ok((jpeg, length))
    }
}

/// What the JPEG of the file at `path` is called: another once that changes.
fn made_name(path: &Path, file: &std::fs::File) -> std::io::Result<PathBuf> {
    let about = file.metadata()?;
    let changed = about.modified()?.duration_since(UNIX_EPOCH);
    let changed = changed.map_or(0, |since| since.as_nanos());
    let of = format!("{}|{}|{changed}", path.display(), about.len());
    let hash = Sha256::digest(of.as_bytes());
    let name: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!("painting-{name}.jpg").into())
}
