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
    /// The same picture small enough for `most` across and down, never
    /// larger than it was: for showing which picture it is.
    pub fn small(&self, most: (u32, u32)) -> Picture {
        /// The most of the picture's pixels that one of the small one's is
        /// the mean of, each way: enough to read, whatever the screen.
        const OF: u32 = 4;
        let by = (self.width as f32 / most.0.max(1) as f32)
            .max(self.height as f32 / most.1.max(1) as f32)
            .max(1.);
        let long = |v: u32| ((v as f32 / by).round() as u32).clamp(v.min(1), v);
        let (width, height) = (long(self.width), long(self.height));
        // The pixels that small pixel `i` stands for, a few across them.
        let from = |i: u32, small: u32, whole: u32| {
            let at = |i: u32| (u64::from(i) * u64::from(whole) / u64::from(small)) as u32;
            let (start, end) = (at(i), at(i + 1).max(at(i) + 1));
            let each = ((end - start) / OF).max(1);
            (start..end).step_by(each as usize)
        };
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height {
            for x in 0..width {
                let (mut sum, mut count) = ([0u32; 4], 0);
                for row in from(y, height, self.height) {
                    for column in from(x, width, self.width) {
                        let at = (row as usize * self.width as usize + column as usize) * 4;
                        for (sum, value) in sum.iter_mut().zip(&self.rgba[at..at + 4]) {
                            *sum += u32::from(*value);
                        }
                        count += 1;
                    }
                }
                rgba.extend(sum.map(|sum| (sum / count) as u8));
            }
        }
        Picture {
            rgba,
            width,
            height,
        }
    }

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
    fn a_small_picture_keeps_its_shape_and_what_is_where() {
        // Left half red, right half blue.
        let rgba = (0..100 * 400)
            .flat_map(|i| match i % 400 < 200 {
                true => [255, 0, 0, 255],
                false => [0, 0, 255, 255],
            })
            .collect();
        let whole = Picture {
            rgba,
            width: 400,
            height: 100,
        };
        let small = whole.small((40, 40));
        assert_eq!((small.width, small.height), (40, 10));
        assert_eq!(small.rgba.len(), 40 * 10 * 4);
        assert_eq!(small.rgba[..4], [255, 0, 0, 255]);
        assert_eq!(small.rgba[39 * 4..40 * 4], [0, 0, 255, 255]);
        // One that fits stays as it is, and a line keeps a pixel.
        let same = whole.small((500, 500));
        assert!(same.rgba == whole.rgba);
        let line = Picture {
            rgba: vec![9; 1000 * 4],
            width: 1000,
            height: 1,
        };
        let line = line.small((50, 50));
        assert_eq!((line.width, line.height), (50, 1));
    }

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
