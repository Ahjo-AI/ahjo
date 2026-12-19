//! Answering with the bytes of a file, for the routes areas keep for what a
//! command cannot carry: whole or one byte range, streamed from the disk as
//! it is sent, and the type a browser needs to be told.

use ahjo_core::Error;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{
    ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, HeaderMap, HeaderValue, X_CONTENT_TYPE_OPTIONS,
};
use axum::response::{IntoResponse, Response};

use crate::serve::Failure;

/// `file`, `length` bytes long: whole, or the part `asked` (a `Range`
/// header) names. `headers` say what it is and what it may do.
pub fn answer(
    file: std::fs::File,
    length: u64,
    asked: Option<&HeaderValue>,
    mut headers: HeaderMap,
) -> Response {
    headers.insert(X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    let asked = asked.and_then(|asked| asked.to_str().ok());
    let (status, start, end) = match asked.map(|asked| byte_range(asked, length)) {
        None | Some(Range::Whole) => (StatusCode::OK, 0, length),
        Some(Range::Part(start, end)) => {
            let shown = format!("bytes {start}-{}/{length}", end - 1);
            headers.insert(CONTENT_RANGE, header(&shown));
            (StatusCode::PARTIAL_CONTENT, start, end)
        }
        Some(Range::Unsatisfiable) => {
            let why = format!("No bytes there: the file has {length}");
            let refused = Error::new("range_not_satisfiable", why);
            let mut refused = Failure(StatusCode::RANGE_NOT_SATISFIABLE, refused).into_response();
            let range = header(&format!("bytes */{length}"));
            refused.headers_mut().insert(CONTENT_RANGE, range);
            return refused;
        }
    };
    headers.insert(CONTENT_LENGTH, HeaderValue::from(end - start));
    let body = Body::from_stream(stream(file, start, end - start));
    (status, headers, body).into_response()
}

fn header(text: &str) -> HeaderValue {
    HeaderValue::from_str(text).expect("digits and words are a header")
}

/// What a `Range` header asks of a file `length` bytes long.
#[derive(Debug, PartialEq)]
enum Range {
    /// No range this route serves (several, or not bytes): the whole file.
    Whole,
    /// Bytes `start..end`.
    Part(u64, u64),
    /// A range wholly past the end, or of nothing.
    Unsatisfiable,
}

/// One `bytes=` range: `a-b`, `a-` or the last `n` bytes, `-n`. An end
/// past the file is the file's end.
fn byte_range(asked: &str, length: u64) -> Range {
    let Some(spec) = asked.trim().strip_prefix("bytes=") else {
        return Range::Whole;
    };
    if spec.contains(',') {
        return Range::Whole;
    }
    let Some((first, last)) = spec.trim().split_once('-') else {
        return Range::Whole;
    };
    let (first, last) = (first.trim(), last.trim());
    let parsed = |n: &str| n.parse::<u64>().ok();
    let (start, end) = match (first.is_empty(), last.is_empty()) {
        (true, true) => return Range::Whole,
        (true, false) => match parsed(last) {
            Some(0) => return Range::Unsatisfiable,
            Some(n) => (length.saturating_sub(n), length),
            None => return Range::Whole,
        },
        (false, _) => {
            let Some(start) = parsed(first) else {
                return Range::Whole;
            };
            let end = if last.is_empty() {
                length
            } else {
                match parsed(last) {
                    Some(last) if last >= start => last.saturating_add(1).min(length),
                    _ => return Range::Whole,
                }
            };
            (start, end)
        }
    };
    if start >= length {
        Range::Unsatisfiable
    } else {
        Range::Part(start, end)
    }
}

/// `count` bytes of `file` from `start`, read a piece at a time as the
/// body is sent.
pub fn stream(
    file: std::fs::File,
    start: u64,
    count: u64,
) -> impl futures_util::Stream<Item = std::io::Result<Vec<u8>>> + Send + use<> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    const PIECE: u64 = 256 << 10;
    let file = tokio::fs::File::from_std(file);
    futures_util::stream::unfold(
        (file, count, false),
        move |(mut file, left, sought)| async move {
            if left == 0 {
                return None;
            }
            if !sought && let Err(e) = file.seek(std::io::SeekFrom::Start(start)).await {
                return Some((Err(e), (file, 0, true)));
            }
            let mut piece = vec![0; PIECE.min(left) as usize];
            match file.read(&mut piece).await {
                // The file shrank since it was measured: what was promised
                // cannot be sent, so the body ends short and the client
                // sees it fail.
                Ok(0) => Some((
                    Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "the file shrank while it was read",
                    )),
                    (file, 0, true),
                )),
                Ok(n) => {
                    piece.truncate(n);
                    Some((Ok(piece), (file, left - n as u64, true)))
                }
                Err(e) => Some((Err(e), (file, 0, true))),
            }
        },
    )
}

/// What a browser needs to know a file of a page as: a page, a script
/// (modules too), a style, media, a document or a font; else bytes.
pub fn served_type(path: &str) -> &'static str {
    let extension = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match extension.as_deref() {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("js" | "mjs" | "cjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("wasm") => "application/wasm",
        Some("txt" | "md" | "csv") => "text/plain; charset=utf-8",
        Some("xml") => "application/xml",
        Some("mp4" | "m4v") => "video/mp4",
        Some("webm") => "video/webm",
        Some("ogv") => "video/ogg",
        Some("mov") => "video/quicktime",
        Some("mp3") => "audio/mpeg",
        Some("m4a" | "aac") => "audio/mp4",
        Some("wav") => "audio/wav",
        Some("ogg" | "oga" | "opus") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("pdf") => "application/pdf",
        Some("glb") => "model/gltf-binary",
        Some("gltf") => "model/gltf+json",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        _ => picture_type(path),
    }
}

/// The type a picture needs to show in an `img`; everything else is bytes.
pub fn picture_type(path: &str) -> &'static str {
    let extension = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match extension.as_deref() {
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("bmp") => "image/bmp",
        Some("ico") => "image/x-icon",
        Some("svg") => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::{Range, byte_range};

    #[test]
    fn a_range_header_reads_as_one_range_or_the_whole() {
        assert_eq!(byte_range("bytes=0-9", 100), Range::Part(0, 10));
        assert_eq!(byte_range("bytes=90-", 100), Range::Part(90, 100));
        assert_eq!(byte_range("bytes=90-500", 100), Range::Part(90, 100));
        assert_eq!(byte_range("bytes=-10", 100), Range::Part(90, 100));
        assert_eq!(byte_range("bytes=-500", 100), Range::Part(0, 100));
        assert_eq!(byte_range("bytes=100-", 100), Range::Unsatisfiable);
        assert_eq!(byte_range("bytes=-0", 100), Range::Unsatisfiable);
        assert_eq!(byte_range("bytes=0-", 0), Range::Unsatisfiable);
        assert_eq!(byte_range("bytes=0-1,5-6", 100), Range::Whole);
        assert_eq!(byte_range("bytes=9-3", 100), Range::Whole);
        assert_eq!(byte_range("lines=1-2", 100), Range::Whole);
    }
}
