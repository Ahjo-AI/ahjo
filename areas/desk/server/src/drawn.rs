//! A round's pictures with the user's marks drawn on them, for an agent
//! that looks at pictures: each mark numbered as `desk show` numbers it, and
//! its words under the picture. A clip has one frame for each moment marked.
//! They are made when asked for and kept in a folder that may be emptied.

use std::cell::Cell;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom, Write as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use ahjo_core::Error;
use ahjo_desk_contract::{CLIPS, DrawnPicture, Mark, MarkKind, Media, Round, Stamp};
use ahjo_desk_engine::{Copies, Patient};
use ahjo_node_kit::program;
use image::{Rgba, RgbaImage};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;
use sha2::{Digest, Sha256};

use crate::blocking;

/// How they are drawn: raised with a change to it, so that those kept are
/// drawn again.
const DRAWN: u8 = 1;
/// A picture larger than this is drawn smaller.
const WIDEST: u32 = 1600;
const TALLEST: u32 = 1200;
/// What one picture may take in memory while it is read.
const MEMORY: u64 = 256 << 20;
/// The most moments of one clip to draw, and lines of words under a picture.
const MOMENTS: usize = 12;
const LINES: usize = 200;
/// One is drawn at a time, whoever asks.
static DRAWING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// The height of a line of words under it.
const LINE: u32 = 26;
const PANEL: Rgba<u8> = Rgba([0x20, 0x20, 0x1e, 0xff]);
const INK: &str = "#eee7da";
const EDGE: &str = "#171715";
/// A mark's colour when it has none.
const COLOUR: &str = "#ffcf69";
/// The app's own monospaced letters, each this share of its size wide, so
/// that they look the same on every machine and a line's width is known.
const LETTERS: &[u8] =
    include_bytes!("../../../../kit/app-kit/assets/fonts/JetBrainsMono-Regular.ttf");
const FAMILY: &str = "JetBrains Mono";
const WIDE: f64 = 0.6;

/// Draws the marked pictures of a round into `folder`.
pub(crate) async fn draw(
    copies: &Arc<Copies>,
    folder: &Path,
    id: &str,
    round: &Round,
) -> Result<Vec<DrawnPicture>, Error> {
    let mut drawn = Vec::new();
    let mut seen = BTreeSet::new();
    for media in round.posted.all_media() {
        let marks: Vec<Mark> = (round.media_marks())
            .filter(|mark| mark.media.as_ref() == Some(&media.id))
            .cloned()
            .collect();
        if marks.is_empty() || !seen.insert(&media.id) {
            continue;
        }
        let copy = find(copies, media).await;
        let mut file = folder.join(name(id, media, copy.is_some(), &marks)?);
        let turn = DRAWING.lock().await;
        if !file.exists() {
            let mut shown = frames(media, copy, &marks).await;
            // ffmpeg is given where a clip is, and it may have been moved to
            // the user's folder before that was read: once for all.
            let is_unread = |frame: &Frame| matches!(frame.picture, Picture::Unread);
            if shown.iter().any(is_unread)
                && let Some(copy) = find(copies, media).await
            {
                shown = frames(media, Some(copy), &marks).await;
            }
            // One that could not be read is drawn as one that is not there,
            // under that name: the next call finds none for the copy, and
            // draws it again.
            let without = folder.join(name(id, media, false, &marks)?);
            let draw = move || {
                let _turn = turn;
                let (sheet, is_read) = sheet(&marks, shown)?;
                let file = if is_read { file } else { without };
                keep(&file, &sheet)?;
                Ok(file)
            };
            file = blocking(draw).await?;
        }
        drawn.push(DrawnPicture {
            media: media.id.clone(),
            path: file.to_string_lossy().into_owned(),
        });
    }
    Ok(drawn)
}

/// The desk's copy of what `media` shows, if it can be read now.
async fn find(copies: &Arc<Copies>, media: &Media) -> Option<(PathBuf, File)> {
    let hash = media.files.first()?.hash.clone();
    let copies = copies.clone();
    blocking(move || copies.find(&hash)).await.ok()
}

fn failed(error: impl std::fmt::Display) -> Error {
    Error::new("not_drawn", error.to_string())
}

/// A name of its own for everything that changes how it looks.
fn name(id: &str, media: &Media, is_there: bool, marks: &[Mark]) -> Result<String, Error> {
    let of = serde_json::to_vec(&(DRAWN, media, is_there, marks)).map_err(failed)?;
    let hash: String = (Sha256::digest(of).iter().take(8))
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok(format!("{id}-{}-{hash}.png", media.id))
}

fn keep(file: &Path, picture: &Pixmap) -> Result<(), Error> {
    let png = picture.encode_png().map_err(failed)?;
    written(file, |part| part.write_all(&png).map_err(failed))
}

/// Writes a file whole, or not at all.
fn written(file: &Path, write: impl FnOnce(&mut File) -> Result<(), Error>) -> Result<(), Error> {
    let folder = file.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(folder).map_err(failed)?;
    let mut part = tempfile::NamedTempFile::new_in(folder).map_err(failed)?;
    write(part.as_file_mut())?;
    part.persist(file).map_err(failed)?;
    Ok(())
}

/// Makes `file`, a JPEG of the picture in `from` no more than `wide` across.
pub(crate) fn small(from: File, wide: u32, file: &Path) -> Result<(), Error> {
    let _turn = DRAWING.blocking_lock();
    let picture = decoded(BufReader::new(Patient(from))).ok_or_else(|| failed("no picture"))?;
    let picture = match picture.width() > wide {
        true => picture.thumbnail(wide, wide * 4),
        false => picture,
    };
    // A JPEG has no see-through parts: they are the page's ground.
    let mut ground = RgbaImage::from_pixel(picture.width(), picture.height(), PANEL);
    image::imageops::overlay(&mut ground, &picture.to_rgba8(), 0, 0);
    let ground = image::DynamicImage::ImageRgba8(ground).to_rgb8();
    written(file, |part| {
        let coder = image::codecs::jpeg::JpegEncoder::new_with_quality(part, 85);
        ground.write_with_encoder(coder).map_err(failed)
    })
}

/// One thing to draw marks on.
struct Frame {
    title: String,
    /// When in the clip it is.
    at: Option<f64>,
    picture: Picture,
}

enum Picture {
    File(File),
    /// A clip's frame; empty when the clip shows nothing then.
    Frame(Vec<u8>),
    /// There is no copy, or ffmpeg failed: whether it could not read the
    /// clip or make it out, it does not say.
    Unread,
}

/// Reads as what is in it does, and notes when that failed: a decoder's own
/// error does not tell a failed read from a broken picture.
struct Noting<'a, R> {
    from: R,
    has_failed: &'a Cell<bool>,
}

impl<R> Noting<'_, R> {
    fn noted<T>(&self, done: std::io::Result<T>) -> std::io::Result<T> {
        if done.is_err() {
            self.has_failed.set(true);
        }
        done
    }
}

impl<R: Read> Read for Noting<'_, R> {
    fn read(&mut self, into: &mut [u8]) -> std::io::Result<usize> {
        let read = self.from.read(into);
        self.noted(read)
    }
}

impl<R: Seek> Seek for Noting<'_, R> {
    fn seek(&mut self, to: SeekFrom) -> std::io::Result<u64> {
        let sought = self.from.seek(to);
        self.noted(sought)
    }
}

/// The picture, or the frames of a clip that have marks on them.
/// `copy` is the desk's own, if it can be read now.
async fn frames(media: &Media, copy: Option<(PathBuf, File)>, marks: &[Mark]) -> Vec<Frame> {
    let file = Path::new(&media.path);
    let (copy, open) = copy.unzip();
    let copy = copy.unwrap_or_default();
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let end = file.extension().map(|end| end.to_ascii_lowercase());
    let is_clip = end.is_some_and(|end| CLIPS.iter().any(|clip| end == *clip));
    if !is_clip {
        return vec![Frame {
            title: name.into_owned(),
            at: None,
            picture: open.map_or(Picture::Unread, Picture::File),
        }];
    }
    let mut times: Vec<f64> = marks.iter().map(moment).collect();
    times.sort_by(f64::total_cmp);
    times.dedup();
    let all = times.len();
    times.truncate(MOMENTS);
    let mut frames = Vec::new();
    for at in times {
        let mut title = format!("{name} at {at:.2}s");
        if all > MOMENTS {
            let _ = write!(title, " — the first {MOMENTS} of {all} marked moments");
        }
        frames.push(Frame {
            title,
            at: Some(at),
            picture: (frame(&copy, at).await).map_or(Picture::Unread, Picture::Frame),
        });
    }
    frames
}

/// When in its clip a mark is, in seconds.
fn moment(mark: &Mark) -> f64 {
    mark.time.unwrap_or_default()
}

/// What `file`'s clip shows at this moment, as a PNG, unless ffmpeg failed.
async fn frame(file: &Path, at: f64) -> Option<Vec<u8>> {
    let mut command = tokio::process::Command::new("ffmpeg");
    command.args(["-v", "error", "-ss", &at.to_string()]);
    // A file, whatever address its name looks like, and no other that a
    // playlist in it names.
    command.args(["-protocol_whitelist", "file"]);
    let mut named = std::ffi::OsString::from("file:");
    named.push(file);
    command.arg("-i").arg(named).args(["-frames:v", "1"]);
    let fits = format!(
        "scale='min({WIDEST},iw)':'min({TALLEST},ih)':force_original_aspect_ratio=decrease"
    );
    command.args(["-vf", &fits]);
    command.args(["-f", "image2pipe", "-vcodec", "png", "-"]);
    let within = Duration::from_secs(30);
    let ran = program::run(command, "ffmpeg", b"", within).await.ok()?;
    ran.status.success().then_some(ran.said)
}

/// The frames under each other, each with its marks and their words, and
/// whether all of them could be read.
fn sheet(marks: &[Mark], frames: Vec<Frame>) -> Result<(Pixmap, bool), Error> {
    let mut is_read = true;
    let panels = (frames.into_iter())
        .map(|frame| {
            let (panel, is_its_read) = panel(marks, frame)?;
            is_read &= is_its_read;
            Ok(panel)
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let wide = panels.iter().map(Pixmap::width).max().unwrap_or(1);
    let tall = panels.iter().map(Pixmap::height).sum::<u32>();
    let mut sheet = Pixmap::new(wide, tall).ok_or_else(|| failed("it has no size"))?;
    let [r, g, b, a] = PANEL.0;
    sheet.fill(resvg::tiny_skia::Color::from_rgba8(r, g, b, a));
    let mut top = 0;
    for panel in &panels {
        let paint = resvg::tiny_skia::PixmapPaint::default();
        sheet.draw_pixmap(0, top, panel.as_ref(), &paint, Transform::identity(), None);
        top += panel.height().cast_signed();
    }
    Ok((sheet, is_read))
}

/// The picture in `from`, by what is in it, whatever it is called.
fn decoded(from: impl std::io::BufRead + std::io::Seek) -> Option<image::DynamicImage> {
    let mut picture = image::ImageReader::new(from).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(MEMORY);
    picture.limits(limits);
    picture.decode().ok()
}

/// One frame with its marks and their words, and whether it could be read:
/// what is no picture was.
fn panel(marks: &[Mark], frame: Frame) -> Result<(Pixmap, bool), Error> {
    let has_failed = Cell::new(false);
    let picture = match frame.picture {
        Picture::Frame(frame) => decoded(std::io::Cursor::new(frame)),
        Picture::File(file) => decoded(BufReader::new(Noting {
            from: Patient(file),
            has_failed: &has_failed,
        })),
        Picture::Unread => {
            has_failed.set(true);
            None
        }
    };
    let is_there = picture.is_some();
    let picture = match picture {
        Some(picture) if picture.width() > WIDEST || picture.height() > TALLEST => {
            picture.thumbnail(WIDEST, TALLEST).to_rgba8()
        }
        Some(picture) => picture.to_rgba8(),
        None => RgbaImage::from_pixel(1000, 600, Rgba([0x24, 0x23, 0x1f, 0xff])),
    };
    let (wide, tall) = picture.dimensions();
    let size = f64::from(wide / 65).max(14.);

    let mut title = frame.title;
    if !is_there {
        title += " — this could not be shown as a picture";
    }
    let fits = (f64::from(wide.saturating_sub(24)) / (size * WIDE)).floor();
    // Never so few that a narrow picture's words go on without end.
    let fits = (fits as usize).max(12);
    let mut lines = wrapped(&title, fits);
    let mut shapes = String::new();
    for (at, mark) in (1..).zip(marks) {
        if frame.at.is_some_and(|when| when != moment(mark)) {
            continue;
        }
        shape(mark, at, (wide, tall), &mut shapes);
        let kind = match mark.stamp {
            Some(stamp) => format!("stamp {}", stamp.word()),
            None => mark.kind.word().into(),
        };
        let said = match mark.text.trim() {
            "" => format!("{at}. {kind}"),
            text => format!("{at}. {kind}: {text}"),
        };
        if lines.len() <= LINES {
            lines.extend(wrapped(&said, fits));
        }
    }
    if lines.len() > LINES {
        lines.truncate(LINES);
        lines.push("… the rest is in the ask".into());
    }

    let longest = lines.iter().map(|line| line.chars().count()).max();
    let words = (longest.unwrap_or_default() as f64 * size * WIDE).ceil() as u32 + 24;
    let (across, down) = (wide.max(words), tall + LINE * lines.len() as u32 + 20);
    let mut page = RgbaImage::from_pixel(across, down, PANEL);
    image::imageops::overlay(&mut page, &picture, 0, 0);
    for (at, line) in (1..).zip(&lines) {
        let y = tall + LINE * at;
        let line = escaped(line);
        let _ = write!(
            shapes,
            r#"<text x="12" y="{y}" font-size="{size}" fill="{INK}">{line}</text>"#
        );
    }
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{across}" height="{down}">{shapes}</svg>"#
    );
    let drawing = usvg::Tree::from_str(&svg, letters()).map_err(failed)?;
    // Nothing on the page is see-through, so its pixels are as they are in
    // a pixmap.
    let size = resvg::tiny_skia::IntSize::from_wh(across, down);
    let mut pixmap = size
        .and_then(|size| Pixmap::from_vec(page.into_raw(), size))
        .ok_or_else(|| failed("it has no size"))?;
    resvg::render(&drawing, Transform::identity(), &mut pixmap.as_mut());
    Ok((pixmap, !has_failed.get()))
}

/// Draws a mark on a picture of this size, with its number.
fn shape(mark: &Mark, number: usize, (wide, tall): (u32, u32), shapes: &mut String) {
    let points: Vec<(f64, f64)> = (mark.points.iter())
        .map(|[x, y]| (x * f64::from(wide), y * f64::from(tall)))
        .collect();
    let (Some(&(mut x, mut y)), Some(&last)) = (points.first(), points.last()) else {
        return;
    };
    let colour = mark.color.as_deref().unwrap_or(COLOUR);
    let thick = f64::from(wide / 350).max(3.);
    let line = format!(r#"fill="none" stroke="{colour}" stroke-width="{thick}""#);
    let _ = match mark.kind {
        MarkKind::Box | MarkKind::Region if points.len() > 1 => {
            let (left, top) = (x.min(last.0), y.min(last.1));
            let (across, down) = ((x - last.0).abs(), (y - last.1).abs());
            write!(
                shapes,
                r#"<path d="M{left} {top}h{across}v{down}h-{across}z" {line}/>"#
            )
        }
        MarkKind::Pen | MarkKind::Ink | MarkKind::Arrow if points.len() > 1 => {
            let mut path = String::from("M");
            for (x, y) in &points {
                let _ = write!(path, "{x} {y} ");
            }
            if mark.kind == MarkKind::Arrow {
                let along = (last.1 - y).atan2(last.0 - x);
                for side in [along - 0.5, along + 0.5] {
                    let (x, y) = (last.0 - 22. * side.cos(), last.1 - 22. * side.sin());
                    let _ = write!(path, "M{} {} {x} {y} ", last.0, last.1);
                }
            }
            write!(shapes, r#"<path d="{path}" {line}/>"#)
        }
        _ => Ok(()),
    };
    if let Some(stamp) = mark.stamp {
        let half = f64::from(wide / 30).max(28.) / 2.;
        stamped(stamp, (x, y), half, colour, shapes);
        // Its number beside it, not over it.
        (x, y) = (x + half + 12., y - half);
    }
    let _ = write!(
        shapes,
        r#"<circle cx="{x}" cy="{y}" r="11" fill="{colour}" stroke="{EDGE}" stroke-width="2"/><text x="{x}" y="{}" font-size="14" text-anchor="middle" fill="{EDGE}">{number}</text>"#,
        y + 5.
    );
}

/// The user's heart, cross or question mark, `half` as high each way.
fn stamped(stamp: Stamp, (x, y): (f64, f64), half: f64, colour: &str, shapes: &mut String) {
    let place = format!(r#"transform="translate({x} {y}) scale({half})""#);
    let edge = format!(r#"stroke="{EDGE}" stroke-width="0.14" paint-order="stroke""#);
    let _ = match stamp {
        Stamp::Keep => write!(
            shapes,
            r#"<path {place} d="M0 0.9C-1.5 -0.1 -0.95 -0.9 -0.5 -0.9C-0.2 -0.9 0 -0.65 0 -0.45C0 -0.65 0.2 -0.9 0.5 -0.9C0.95 -0.9 1.5 -0.1 0 0.9z" fill="{colour}" {edge}/>"#
        ),
        Stamp::Lose => write!(
            shapes,
            r#"<g {place} fill="none"><path d="M-0.7 -0.7L0.7 0.7M0.7 -0.7L-0.7 0.7" stroke="{EDGE}" stroke-width="0.5"/><path d="M-0.7 -0.7L0.7 0.7M0.7 -0.7L-0.7 0.7" stroke="{colour}" stroke-width="0.3"/></g>"#
        ),
        Stamp::Unclear => write!(
            shapes,
            r#"<text {place} y="0.8" font-size="2.2" text-anchor="middle" fill="{colour}" {edge}>?</text>"#
        ),
    };
}

/// The text in lines of at most `fits` characters, broken between words
/// where there is room for one.
fn wrapped(text: &str, fits: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut room = fits;
    for word in text.split_whitespace() {
        let mut left: Vec<char> = word.chars().collect();
        if room < fits && left.len() < room {
            lines.last_mut().expect("it has one").push(' ');
            room -= 1;
        } else if room < fits {
            lines.push(String::new());
            room = fits;
        }
        while left.len() > room {
            let rest = left.split_off(room);
            lines.last_mut().expect("it has one").extend(left);
            lines.push(String::new());
            (left, room) = (rest, fits);
        }
        room -= left.len();
        lines.last_mut().expect("it has one").extend(left);
    }
    lines
}

/// `text` as it stands in an SVG.
fn escaped(text: &str) -> String {
    let mut safe = String::new();
    for letter in text.chars() {
        match letter {
            '&' => safe.push_str("&amp;"),
            '<' => safe.push_str("&lt;"),
            '>' => safe.push_str("&gt;"),
            // Not allowed in one at all.
            '\u{fffe}' | '\u{ffff}' => {}
            letter if letter.is_control() => {}
            letter => safe.push(letter),
        }
    }
    safe
}

fn letters() -> &'static usvg::Options<'static> {
    static LETTERS_ONLY: OnceLock<usvg::Options<'static>> = OnceLock::new();
    LETTERS_ONLY.get_or_init(|| {
        let mut fonts = usvg::fontdb::Database::new();
        fonts.load_font_data(LETTERS.to_vec());
        usvg::Options {
            font_family: FAMILY.into(),
            fontdb: Arc::new(fonts),
            ..usvg::Options::default()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_failed_read_is_told_from_what_is_no_picture() {
        let dir = tempfile::tempdir().unwrap();
        let text = dir.path().join("page.html");
        std::fs::write(&text, "<p>Oak</p>").unwrap();
        let is_read = |picture| {
            let title = "oak.png".into();
            let frame = Frame {
                title,
                at: None,
                picture,
            };
            sheet(&[], vec![frame]).unwrap().1
        };
        assert!(is_read(Picture::File(File::open(&text).unwrap())));
        // A folder opens, and every read of it fails.
        assert!(!is_read(Picture::File(File::open(dir.path()).unwrap())));
        assert!(!is_read(Picture::Unread));
        assert!(is_read(Picture::Frame(Vec::new())));
    }

    #[test]
    fn words_are_broken_to_fit_and_none_is_lost() {
        assert_eq!(wrapped("the oak one lasts", 8), ["the oak", "one", "lasts"]);
        assert_eq!(wrapped("a unbreakable", 5), ["a", "unbre", "akabl", "e"]);
        assert_eq!(wrapped("exact fit", 5), ["exact", "fit"]);
        assert_eq!(wrapped("", 5), [""]);
    }
}
