//! The window's own pixels, as it shows now: what a report attaches so
//! whoever reads it sees what the user saw. The app binary reads them
//! from its platform's window (Swarm's `capture`) and hands the hub how
//! ([`Capture`]); an app or test that names none captures nothing.

use crate::pin_layer::Shown;
use ahjo_core::Error;
use gpui::{App, Bounds, DisplayId, Pixels, Window};

/// Runs `then` once the window shows what it draws next: for a picture that
/// must not show what was just closed. A frame's callback runs before that
/// frame is drawn, so the second sees it drawn, and the third gives the
/// desktop time to show it. A window that is not on screen draws no frame.
pub fn once_shown(window: &mut Window, then: impl FnOnce(&mut Window, &mut App) + 'static) {
    window.refresh();
    window.on_next_frame(move |window, _| {
        window.on_next_frame(move |window, _| window.on_next_frame(then));
    });
}

/// A window's pixels, top row first, four bytes (RGBA) each.
#[derive(Clone)]
pub struct Picture {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

impl Picture {
    /// The picture as a PNG file's bytes.
    pub fn png(&self) -> Result<Vec<u8>, Error> {
        let failed = |e: png::EncodingError| Error::new("capture_failed", e.to_string());
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(failed)?;
        writer.write_image_data(&self.rgba).map_err(failed)?;
        writer.finish().map_err(failed)?;
        Ok(out)
    }
}

/// How a window is captured: the app binary's platform capture, a test's
/// own picture under gpui's test platform, which has no pixels, or
/// [`none`].
pub type Capture = fn(&Window) -> Result<Picture, Error>;

/// One monitor as it shows now, with the windows on it: what a report
/// stands on when the app can read the screen (ADR 0008).
pub struct Screen {
    pub picture: Picture,
    /// The monitor, where a window of the app's would cover it.
    pub bounds: Bounds<Pixels>,
    /// Which monitor that is to gpui; `None` where a test makes one up.
    pub display: Option<DisplayId>,
    /// The windows on it, the front one first, placed from its corner.
    pub windows: Vec<Shown>,
}

/// How the monitor under the pointer is captured: the app binary's
/// platform capture, or [`no_screen`].
pub type CaptureScreen = fn(&App) -> Result<Screen, Error>;

/// What an app that cannot read the screen answers.
pub fn no_screen(_: &App) -> Result<Screen, Error> {
    Err(Error::new(
        "capture_unsupported",
        "this app does not capture the screen",
    ))
}

/// What an app that names no way to capture answers.
pub fn none(_: &Window) -> Result<Picture, Error> {
    Err(Error::new(
        "capture_unsupported",
        "this app does not capture its window",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_is_written_as_a_png_of_its_size() {
        let picture = Picture {
            rgba: [10, 20, 30, 255].repeat(6),
            width: 3,
            height: 2,
        };
        let png = picture.png().unwrap();
        let decoder = png::Decoder::new(std::io::Cursor::new(png));
        let reader = decoder.read_info().unwrap();
        let info = reader.info();
        assert_eq!((info.width, info.height), (3, 2));
    }
}
