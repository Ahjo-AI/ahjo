//! The icon a plugin's page brings, drawn before its name in the panel's
//! head (ADR 0007). The page's own `<link rel="icon">` is it, as in a
//! browser, or else its program's `/icon.svg`; a page with neither has
//! none. The page draws it to one small PNG, so the app decodes one format
//! at one size, whatever the program serves.

use base64::Engine;
use gpui::{
    Image, ImageFormat, IntoElement, ParentElement, RenderImage, Styled, SvgRenderer, div, img,
    prelude::*, px,
};
use std::sync::Arc;

/// Runs on every load, beside `fact::READY_SCRIPT`: it posts the page's
/// icon, drawn whole in the middle of a square [`SIDE`] wide, or nothing
/// when it has none, so a page loaded again without one loses the old. An
/// icon of another origin that does not let the page read it is none.
pub const SCRIPT: &str = r#"(() => {
  if (window.top !== window) return;
  const side = 64;
  const send = async () => {
    const link = document.querySelector('link[rel~="icon" i]');
    let png = "";
    for (const address of [link && link.href, "/icon.svg"]) try {
      if (!address) continue;
      const icon = new Image();
      icon.src = address;
      await icon.decode();
      const wide = icon.naturalWidth || side, high = icon.naturalHeight || side;
      const scale = side / Math.max(wide, high);
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = side;
      canvas.getContext("2d").drawImage(icon,
        (side - wide * scale) / 2, (side - high * scale) / 2, wide * scale, high * scale);
      png = canvas.toDataURL("image/png").split(",")[1];
      break;
    } catch (none) {
      console.debug("no icon for Swarm's panel at", address, none);
    }
    window.ipc && window.ipc.postMessage("ahjo-plugin:icon:" + png);
  };
  if (document.readyState === "loading") addEventListener("DOMContentLoaded", send);
  else send();
})();"#;

/// What the page's message starts with when it brings its icon; the PNG
/// follows in base64.
pub const MESSAGE: &str = "ahjo-plugin:icon:";

/// The icon's width and height as the page draws it, in pixels: sharp at
/// [`DRAWN`] on a screen at three times the size.
const SIDE: u32 = 64;

/// The most a message's icon is, in base64: the square's pixels take 22 KB
/// even uncompressed.
pub const MOST: usize = 64 * 1024;

/// The icon's side in the head, a little over the name's letters.
const DRAWN: f32 = 18.;

/// The icon in `said`, what follows [`MESSAGE`]; `None` when it is not a
/// PNG of the size asked for, whose pixels alone bound what decoding takes.
pub fn read(said: &str, svg: SvgRenderer) -> Option<Arc<RenderImage>> {
    if said.len() > MOST {
        return None;
    }
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(said)
        .ok()?;
    let side = SIDE.to_be_bytes();
    let head = [b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".as_slice(), &side, &side].concat();
    if !bytes.starts_with(&head) {
        return None;
    }
    Image::from_bytes(ImageFormat::Png, bytes)
        .to_image_data(svg)
        .ok()
}

/// Plugin `name`'s icon, as the head draws it.
pub fn drawn(name: &str, icon: Arc<RenderImage>) -> impl IntoElement {
    let selector = format!("plugin-icon-{name}");
    div()
        .debug_selector(move || selector)
        .flex_none()
        .size(px(DRAWN))
        .child(img(icon).size_full())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A 64 by 64 PNG, as the page posts one.
    pub const SQUARE: &str = "iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAYAAACqaXHeAAAAZklEQVR42u3QQREAAAQAMM30/4mgCTmcPVZgkV3zWQgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAECBAgQIECAAAH3LQBN4rOGiEMIAAAAAElFTkSuQmCC";
    /// One a pixel wider.
    const WIDER: &str = "iVBORw0KGgoAAAANSUhEUgAAAEEAAABACAYAAABFqxrgAAAAZ0lEQVR42u3QQREAAAQAMM30/4mgCTmcPVZgkV3zXUiQIEGCBAkSJEiQIEGCBAkSJEiQIEGCBAkSJEiQIEGCBAkSJEiQIEGCBAkSJEiQIEGCBAkSJEiQIEGCBAkSJEiQIEGCBAkSLluxZp5CcCOVQAAAAABJRU5ErkJggg==";

    #[gpui::test]
    fn only_a_png_of_the_size_asked_for_is_an_icon(cx: &mut gpui::TestAppContext) {
        let svg = cx.update(|cx| cx.svg_renderer());
        let read = |said: &str| read(said, svg.clone());
        assert_eq!(read(SQUARE).unwrap().size(0).width.0, SIDE as i32);
        assert!(read(WIDER).is_none(), "another size");
        assert!(read("PHN2Zy8+").is_none(), "an SVG");
        assert!(read("not base64!").is_none());
        assert!(read(&SQUARE[..100]).is_none(), "cut short");
        assert!(read(&"A".repeat(MOST + 4)).is_none(), "too long");
    }

    #[test]
    fn the_script_draws_the_size_and_says_the_message_the_app_reads() {
        assert!(SCRIPT.contains(&format!("const side = {SIDE};")));
        assert!(SCRIPT.contains(&format!("{MESSAGE:?} + png")));
    }
}
