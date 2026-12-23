//! Files' HTTP routes. Every request names a node and a path on it; this node
//! answers for itself. Paths are the node's own absolute paths.

use std::sync::Arc;

use ahjo_files_contract::{
    At, DropAt, Dropped, FILE_BYTES_PATH, FILE_WHOLE_PATH, FOLDER_FILE_PATH, InFolder, SaveAt,
};
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Query, State};
use axum::http::StatusCode;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_LENGTH, CONTENT_SECURITY_POLICY, CONTENT_TYPE, HeaderMap, HeaderValue,
    RANGE, X_CONTENT_TYPE_OPTIONS,
};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};

use super::Files;
use super::disk;
use super::error::FilesError;
use ahjo_node_kit::bytes;
use ahjo_node_kit::drops::{self, Drops};

/// The most one read or save carries.
pub const MAX_BYTES: u64 = 64 << 20;

pub fn routes(files: Arc<Files>, drops: Arc<Drops>) -> Router {
    Router::new()
        .route(FILE_BYTES_PATH, get(read).put(save).post(create_file))
        .route(FILE_WHOLE_PATH, get(read_whole))
        .route(FOLDER_FILE_PATH, get(read_in_folder))
        .layer(DefaultBodyLimit::max(MAX_BYTES as usize))
        .with_state(files)
        .merge(drop_routes(drops))
        .layer(axum::middleware::map_response(coded_rejection))
}

type Shared = State<Arc<Files>>;

/// A file's bytes. Served so a page can show a picture, and never run one:
/// the type is only ever an image's or plain bytes, and the policy sandboxes
/// anything opened on its own.
async fn read(State(files): Shared, Query(at): Query<At>) -> Result<Response, FilesError> {
    let kind = bytes::picture_type(&at.path);
    let bytes = blocking(&files, &at.node, move |f| {
        disk::read(&f.roots, &at.path, MAX_BYTES)
    })
    .await?;
    let headers = [
        (CONTENT_TYPE, HeaderValue::from_static(kind)),
        (CACHE_CONTROL, HeaderValue::from_static("no-store")),
        (CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox")),
        (X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
    ];
    Ok((headers, bytes).into_response())
}

/// A file under a root, whole, streamed from the disk as it is sent, so any
/// size serves: for a copy of it to be made elsewhere. Plain bytes, never
/// run.
async fn read_whole(State(files): Shared, Query(at): Query<At>) -> Result<Response, FilesError> {
    let name = at.path.clone();
    let (file, length) = blocking(&files, &at.node, move |f| {
        let (file, _) = f.roots.open(&at.path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(FilesError::NotFile);
        }
        Ok((file, meta.len()))
    })
    .await?;
    let headers = [
        (
            CONTENT_TYPE,
            HeaderValue::from_static("application/octet-stream"),
        ),
        (CACHE_CONTROL, HeaderValue::from_static("no-store")),
        (CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox")),
        (X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        (CONTENT_LENGTH, HeaderValue::from(length)),
    ];
    let body = axum::body::Body::from_stream(bytes::stream(file, &name, 0, length));
    Ok((headers, body).into_response())
}

/// A file of an opened folder, whole or the one byte range asked for,
/// streamed from the disk as it is sent: never read whole, so any size
/// serves. Typed by its name, as a browser needs it to run a script or play
/// a video. Opened on the node's own address it still runs nothing (the
/// policy sandboxes it); the app serves it to its web view under its own
/// scheme.
async fn read_in_folder(
    State(files): Shared,
    Query(at): Query<InFolder>,
    headers: HeaderMap,
) -> Result<Response, FilesError> {
    let kind = bytes::served_type(&at.path);
    let name = at.path.clone();
    let (file, length) = blocking(&files, &at.node, move |f| {
        let (file, _) = f.roots.open_in_folder(&at.folder, &at.path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(FilesError::NotFile);
        }
        Ok((file, meta.len()))
    })
    .await?;
    let mut out = HeaderMap::new();
    out.insert(CONTENT_TYPE, HeaderValue::from_static(kind));
    out.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    out.insert(CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox"));
    Ok(bytes::answer(file, &name, length, headers.get(RANGE), out))
}

async fn save(
    State(files): Shared,
    Query(at): Query<SaveAt>,
    body: Bytes,
) -> Result<StatusCode, FilesError> {
    blocking(&files, &at.node, move |f| {
        disk::save(&f.roots, &at.path, &body, at.base.as_deref())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A new file, empty or with the body's bytes; never over an existing one.
async fn create_file(
    State(files): Shared,
    Query(at): Query<At>,
    body: Bytes,
) -> Result<StatusCode, FilesError> {
    blocking(&files, &at.node, move |f| {
        disk::upload(&f.roots, &at.path, &body)
    })
    .await?;
    Ok(StatusCode::CREATED)
}

/// Runs a disk operation off the async threads, once the request is known to
/// be for this node.
async fn blocking<T: Send + 'static>(
    files: &Arc<Files>,
    node: &str,
    work: impl FnOnce(&Files) -> Result<T, FilesError> + Send + 'static,
) -> Result<T, FilesError> {
    if !node.is_empty() && node != files.node {
        return Err(FilesError::OtherNode(node.to_owned()));
    }
    let files = files.clone();
    tokio::task::spawn_blocking(move || work(&files))
        .await
        .map_err(|error| FilesError::Io(std::io::Error::other(error)))?
}

impl IntoResponse for FilesError {
    fn into_response(self) -> Response {
        let error = ahjo_core::Error::from(self);
        let status =
            super::error::failure_status(&error).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
        ahjo_node_kit::serve::Failure(status, error).into_response()
    }
}

fn drop_routes(drops: Arc<Drops>) -> Router {
    Router::new()
        .route(ahjo_files_contract::DROPS_PATH, post(drop_file))
        .layer(DefaultBodyLimit::max(drops::MAX_BYTES))
        .with_state(drops)
}

async fn drop_file(
    State(drops): State<Arc<Drops>>,
    Query(at): Query<DropAt>,
    body: Bytes,
) -> Response {
    let result = tokio::task::spawn_blocking(move || drops.write(&at.name, &at.user, &body)).await;
    match result {
        Ok(Ok(path)) => (StatusCode::CREATED, Json(Dropped { path })).into_response(),
        Ok(Err(error)) => ahjo_node_kit::serve::Failure(
            StatusCode::BAD_REQUEST,
            ahjo_core::Error::new("drop_failed", format!("{error:#}")),
        )
        .into_response(),
        Err(error) => ahjo_node_kit::serve::Failure(
            StatusCode::INTERNAL_SERVER_ERROR,
            ahjo_core::Error::new("io_error", error.to_string()),
        )
        .into_response(),
    }
}

/// Axum's extractor failures also use the node's coded error envelope.
async fn coded_rejection(response: Response) -> Response {
    let status = response.status();
    if !status.is_client_error()
        || response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.starts_with("application/json"))
    {
        return response;
    }
    let message = axum::body::to_bytes(response.into_body(), 64 * 1024)
        .await
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_else(|_| "Request could not be read".into());
    let code = if status == StatusCode::PAYLOAD_TOO_LARGE {
        "too_large"
    } else {
        "bad_request"
    };
    ahjo_node_kit::serve::Failure(status, ahjo_core::Error::new(code, message)).into_response()
}
