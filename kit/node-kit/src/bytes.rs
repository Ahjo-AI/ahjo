//! Answering with the bytes of a file, for the routes areas keep for what a
//! command cannot carry: whole or one byte range, streamed from the disk as
//! it is sent, and the type a browser needs to be told.

use std::time::Duration;

use ahjo_core::Error;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{
    ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, HeaderMap, HeaderValue, X_CONTENT_TYPE_OPTIONS,
};
use axum::response::{IntoResponse, Response};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeek, AsyncSeekExt};

use crate::serve::Failure;

/// `file`, `length` bytes long: whole, or the part `asked` (a `Range`
/// header) names. `headers` say what it is and what it may do; `name` is
/// what stderr calls it if it cannot all be sent.
pub fn answer(
    file: std::fs::File,
    name: &str,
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
    let body = Body::from_stream(stream(file, name, start, end - start));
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
/// body is sent. A body that ends short is said on stderr under `name`: who
/// asked sees only that it did.
pub fn stream(
    file: std::fs::File,
    name: &str,
    start: u64,
    count: u64,
) -> impl futures_util::Stream<Item = std::io::Result<Vec<u8>>> + Send + use<> {
    let file = tokio::fs::File::from_std(file);
    pieces(file, name.to_owned(), start, count, |said| {
        eprintln!("{said}")
    })
}

/// `stream`, with what is said of a body that ends short given to `say`.
fn pieces<R: AsyncRead + AsyncSeek + Unpin + Send>(
    file: R,
    name: String,
    start: u64,
    count: u64,
    say: impl Fn(String) + Send,
) -> impl futures_util::Stream<Item = std::io::Result<Vec<u8>>> + Send {
    let cut = move |left: u64, error: &std::io::Error| {
        let sent = count - left;
        say(format!(
            "{name:?} was sent cut short, {sent} of {count} bytes: {error}"
        ));
    };
    const PIECE: u64 = 256 << 10;
    futures_util::stream::unfold(
        (file, cut, count, false),
        move |(mut file, cut, left, sought)| async move {
            if left == 0 {
                return None;
            }
            let read = async {
                if !sought {
                    file.seek(std::io::SeekFrom::Start(start)).await?;
                }
                let mut piece = vec![0; PIECE.min(left) as usize];
                let read = read_patiently(&mut file, &mut piece).await?;
                if read == 0 {
                    // What was promised cannot be sent.
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "the file shrank while it was read",
                    ));
                }
                piece.truncate(read);
                Ok(piece)
            };
            match read.await {
                Ok(piece) => {
                    let left = left - piece.len() as u64;
                    Some((Ok(piece), (file, cut, left, true)))
                }
                // The body ends short, and the client sees it fail.
                Err(error) => {
                    cut(left, &error);
                    Some((Err(error), (file, cut, 0, true)))
                }
            }
        },
    )
}

/// How long to wait before each new try of a read that failed for memory:
/// less in all than a browser waits.
const WAITS: [Duration; 4] = [
    Duration::from_millis(50),
    Duration::from_millis(200),
    Duration::from_millis(500),
    Duration::from_millis(1000),
];

/// Reads, and tries again when the drive had no memory to answer with: WSL
/// reads a Windows drive in pieces that each need an unbroken run of the
/// kernel's memory, and on a busy machine there may be none at that moment.
async fn read_patiently(
    file: &mut (impl AsyncRead + Unpin),
    into: &mut [u8],
) -> std::io::Result<usize> {
    for wait in WAITS {
        match file.read(into).await {
            Err(error) if error.kind() == std::io::ErrorKind::OutOfMemory => {
                tokio::time::sleep(wait).await
            }
            read => return read,
        }
    }
    file.read(into).await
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
    use std::io::{ErrorKind, SeekFrom};
    use std::pin::Pin;
    use std::sync::Mutex;
    use std::task::{Context, Poll};

    use futures_util::StreamExt;
    use tokio::io::{AsyncRead, AsyncSeek, ReadBuf};

    use super::{Range, byte_range, pieces};

    /// A file that fails for memory `fails` times once `good` bytes are read.
    struct Busy {
        text: &'static [u8],
        good: usize,
        fails: usize,
        at: usize,
    }

    impl AsyncRead for Busy {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _: &mut Context<'_>,
            into: &mut ReadBuf<'_>,
        ) -> Poll<std::io::Result<()>> {
            if self.at >= self.good && self.fails > 0 {
                self.fails -= 1;
                return Poll::Ready(Err(ErrorKind::OutOfMemory.into()));
            }
            let end = match self.at < self.good {
                true => self.good,
                false => self.text.len(),
            };
            into.put_slice(&self.text[self.at..end]);
            self.at = end;
            Poll::Ready(Ok(()))
        }
    }

    impl AsyncSeek for Busy {
        fn start_seek(mut self: Pin<&mut Self>, to: SeekFrom) -> std::io::Result<()> {
            let SeekFrom::Start(at) = to else {
                panic!("only from the start");
            };
            self.at = at as usize;
            Ok(())
        }

        fn poll_complete(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<std::io::Result<u64>> {
            Poll::Ready(Ok(self.at as u64))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_busy_drive_does_not_cut_a_file_short_and_one_that_stays_so_is_told_of() {
        let sent = |fails| async move {
            let busy = Busy {
                text: b"a picture",
                good: 4,
                fails,
                at: 0,
            };
            let told = Mutex::new(Vec::new());
            let say = |said| told.lock().unwrap().push(said);
            let read: Vec<_> = pieces(busy, "a.png".into(), 2, 7, say).collect().await;
            let failed = read.iter().any(Result::is_err);
            let sent: Vec<u8> = read.into_iter().flatten().flatten().collect();
            (sent, failed, told.into_inner().unwrap())
        };
        assert_eq!(sent(1).await, (b"picture".to_vec(), false, vec![]));
        let told = vec!["\"a.png\" was sent cut short, 2 of 7 bytes: out of memory".to_owned()];
        assert_eq!(sent(usize::MAX).await, (b"pi".to_vec(), true, told));
    }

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
