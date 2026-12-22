//! The harness marks, as CHROTE draws them (harnessMarks.tsx): Claude
//! Code's own critter in its colour, Codex's knot in the text colour, a
//! shell its prompt.

use crate::theme::{mark, size, theme};
use gpui::{
    AnyElement, App, Hsla, Image, ImageFormat, IntoElement, ParentElement, Rgba, Styled, div, px,
};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

const CLAUDE: &str = "M20.998 10.949H24v3.102h-3v3.028h-1.487V20H18v-2.921h-1.487V20H15v-2.921H9V20H7.488v-2.921H6V20H4.487v-2.921H3V14.05H0V10.95h3V5h17.998v5.949zM6 10.949h1.488V8.102H6v2.847zm10.51 0H18V8.102h-1.49v2.847z";
const CODEX: &str = "M8.086.457a6.105 6.105 0 013.046-.415c1.333.153 2.521.72 3.564 1.7a.117.117 0 00.107.029c1.408-.346 2.762-.224 4.061.366l.063.03.154.076c1.357.703 2.33 1.77 2.918 3.198.278.679.418 1.388.421 2.126a5.655 5.655 0 01-.18 1.631.167.167 0 00.04.155 5.982 5.982 0 011.578 2.891c.385 1.901-.01 3.615-1.183 5.14l-.182.22a6.063 6.063 0 01-2.934 1.851.162.162 0 00-.108.102c-.255.736-.511 1.364-.987 1.992-1.199 1.582-2.962 2.462-4.948 2.451-1.583-.008-2.986-.587-4.21-1.736a.145.145 0 00-.14-.032c-.518.167-1.04.191-1.604.185a5.924 5.924 0 01-2.595-.622 6.058 6.058 0 01-2.146-1.781c-.203-.269-.404-.522-.551-.821a7.74 7.74 0 01-.495-1.283 6.11 6.11 0 01-.017-3.064.166.166 0 00.008-.074.115.115 0 00-.037-.064 5.958 5.958 0 01-1.38-2.202 5.196 5.196 0 01-.333-1.589 6.915 6.915 0 01.188-2.132c.45-1.484 1.309-2.648 2.577-3.493.282-.188.55-.334.802-.438.286-.12.573-.22.861-.304a.129.129 0 00.087-.087A6.016 6.016 0 015.635 2.31C6.315 1.464 7.132.846 8.086.457zm-.804 7.85a.848.848 0 00-1.473.842l1.694 2.965-1.688 2.848a.849.849 0 001.46.864l1.94-3.272a.849.849 0 00.007-.854l-1.94-3.393zm5.446 6.24a.849.849 0 000 1.695h4.848a.849.849 0 000-1.696h-4.848z";
const GROK: &str = "M18.54 30.58L34.496 18.786C35.278 18.206 36.396 18.432 36.77 19.33C38.73 24.068 37.854 29.76 33.95 33.668C30.048 37.576 24.616 38.432 19.652 36.48L14.23 38.994C22.008 44.316 31.452 43 37.354 37.088C42.036 32.4 43.486 26.01 42.13 20.248L42.142 20.262C40.176 11.798 42.626 8.414 47.642 1.496C47.762 1.332 47.882 1.168 48 1L41.398 7.61V7.59L18.534 30.584M15.246 33.446C9.662 28.106 10.626 19.844 15.388 15.078C18.91 11.552 24.682 10.112 29.72 12.228L35.13 9.728C34.0055 8.90083 32.7752 8.22817 31.472 7.728C28.1956 6.38699 24.5958 6.04479 21.1254 6.74442C17.655 7.44405 14.4689 9.15428 11.968 11.66C6.902 16.732 5.308 24.532 8.044 31.188C10.088 36.162 6.738 39.68 3.364 43.232C2.166 44.492 0.966 45.75 0 47.082L15.24 33.452";
/// Pi's own mark (pi.dev/logo.svg), its three pieces as one shape.
const PI: &str = "M165.29 165.29H517.36V400H400V517.36H282.65V634.72H165.29ZM282.65 282.65V400H400V282.65ZM517.36 400H634.72V634.72H517.36Z";
/// A freehand stroke, drawn for Freehand's mark.
const FREEHAND: &str = "M2 19.5C4.6 12 7.2 4 10.6 4c3.2 0 1.6 11.5 4.3 11.5C17.4 15.5 18.6 7 22 7v3c-1.6 0-2.7 8.5-7.1 8.5-4.4 0-3.4-11.5-4.3-11.5C8.9 7 6.9 13.4 4.9 20.5z";
/// Antigravity's arch, drawn for this mark.
const ANTIGRAVITY: &str =
    "M1 21C5 21 6.5 3 12 3s7 18 11 18h-5.5c-1.9 0-2.9-10-5.5-10s-3.6 10-5.5 10z";

fn svg(path: &str, fill: &str) -> Arc<Image> {
    svg_in(path, fill, "0 0 24 24")
}

fn svg_in(path: &str, fill: &str, view_box: &str) -> Arc<Image> {
    // Drawn at 4x so the rasterised mark stays sharp at 14 px on any scale.
    let s = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="{view_box}"><path fill="{fill}" fill-rule="evenodd" clip-rule="evenodd" d="{path}"/></svg>"#
    );
    Arc::new(Image::from_bytes(ImageFormat::Svg, s.into_bytes()))
}

thread_local! {
    static MARKS: RefCell<HashMap<String, Arc<Image>>> = RefCell::new(HashMap::new());
}

fn cached(key: String, make: impl FnOnce() -> Arc<Image>) -> Arc<Image> {
    MARKS.with(|m| m.borrow_mut().entry(key).or_insert_with(make).clone())
}

fn hex(c: Hsla) -> String {
    let r = Rgba::from(c);
    format!(
        "#{:02x}{:02x}{:02x}",
        (r.r * 255.).round() as u8,
        (r.g * 255.).round() as u8,
        (r.b * 255.).round() as u8
    )
}

/// The mark of `harness` at `px_size`; none for a harness without one.
pub fn harness_mark(harness: &str, px_size: f32, cx: &App) -> Option<AnyElement> {
    let t = theme(cx);
    let image = match harness {
        "claude-code" | "claude" => cached("claude".into(), || svg(CLAUDE, mark::CLAUDE)),
        "codex" => {
            let fill = hex(t.text);
            cached(format!("codex{fill}"), || svg(CODEX, &fill))
        }
        "grok-build" | "grok" => {
            let fill = hex(t.text);
            cached(format!("grok{fill}"), || svg_in(GROK, &fill, "0 0 48 48"))
        }
        "pi" => {
            let fill = hex(t.text);
            cached(format!("pi{fill}"), || svg_in(PI, &fill, "130 130 540 540"))
        }
        "antigravity" | "agy" => {
            let fill = hex(t.text);
            cached(format!("antigravity{fill}"), || svg(ANTIGRAVITY, &fill))
        }
        "freehand" => {
            let fill = hex(t.text);
            cached(format!("freehand{fill}"), || svg(FREEHAND, &fill))
        }
        "shell" => {
            return Some(
                div()
                    .text_size(px(px_size * size::SHELL_MARK))
                    .text_color(t.text2)
                    .child(">_")
                    .into_any_element(),
            );
        }
        _ => return None,
    };
    Some(
        gpui::img(image)
            .size(px(px_size))
            .flex_none()
            .into_any_element(),
    )
}
