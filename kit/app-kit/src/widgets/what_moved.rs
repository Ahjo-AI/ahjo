//! What moved, in every app: the notes of Ahjo's versions
//! (`ahjo_core::versions`) in a popup, newest first, each under its name
//! and date. Settings offer it from the app's Version row ([`row_words`]);
//! after Update restarts an app into a newer version, its notice does
//! (`update::Updates::moved`). Escape, a press outside or the popup's ×
//! closes it.

use crate::frame::AppFrame;
use crate::popup::{Popup, Spot};
use crate::theme::{size, theme};
use crate::widgets::{kit, pane};
use ahjo_core::versions::Version;
use gpui::{
    App, AppContext, Context, Entity, FocusHandle, IntoElement, Render, Window, div, prelude::*, px,
};

/// The popup's width, and how tall it grows before it scrolls.
const WIDTH: f32 = 440.;
const TALLEST: f32 = 460.;

pub struct WhatMoved {
    versions: Vec<Version>,
    focus: FocusHandle,
}

/// Opens `versions`' notes beside `spot`.
pub fn open(
    frame: &Entity<AppFrame>,
    owner: &str,
    spot: Spot,
    versions: Vec<Version>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<WhatMoved> {
    let view = cx.new(|cx| WhatMoved {
        versions,
        focus: cx.focus_handle(),
    });
    let focus = view.read(cx).focus.clone();
    let popup = Popup::beside(spot, view.clone()).focus(focus.clone());
    frame.update(cx, |f, cx| f.open_popup(owner, popup, cx));
    window.focus(&focus, cx);
    view
}

/// What a Settings Version row says: the version this build is, or, for a
/// build that is none, the last it follows.
pub fn row_words(versions: &[Version], build: &str) -> String {
    match ahjo_core::versions::of(versions, build) {
        Some(v) => format!("{}, deployed {}.", v.name(), v.date),
        None => match versions.first() {
            Some(v) => format!("A build after {}, not deployed as a version.", v.name()),
            None => "A build from before versions were counted.".into(),
        },
    }
}

/// The notice an app shows once Update has restarted it into a newer
/// version: which, and What moved, which opens the notes where it was
/// pressed.
pub fn notice(
    frame: &Entity<AppFrame>,
    owner: &'static str,
    moved: Vec<Version>,
) -> crate::frame::Status {
    let name = moved.first().map(Version::name).unwrap_or_default();
    let frame = frame.downgrade();
    crate::frame::Status::new(format!("{name} is in place")).action(
        "What moved",
        move |window, cx| {
            if let Some(frame) = frame.upgrade() {
                let spot = Spot::point(window.mouse_position());
                open(&frame, owner, spot, moved.clone(), window, cx);
            }
        },
    )
}

impl Render for WhatMoved {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        let mut list = pane::scroll("what-moved-list")
            .max_h(px(TALLEST))
            .px(px(size::ROW_PAD))
            .pb(px(size::ROW_PAD))
            .gap(px(14.));
        for v in &self.versions {
            let mut notes = div().flex().flex_col().gap(px(4.));
            for line in v.notes.lines().map(str::trim).filter(|l| !l.is_empty()) {
                notes = notes.child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(div().text_color(t.dim).child("·"))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_color(t.text)
                                .child(line.to_owned()),
                        ),
                );
            }
            list = list.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_color(t.text)
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .child(v.name()),
                            )
                            .child(
                                div()
                                    .text_size(px(size::SMALL))
                                    .text_color(t.dim)
                                    .child(v.date.clone()),
                            ),
                    )
                    .child(notes),
            );
        }
        div()
            .id("what-moved")
            .debug_selector(|| "what-moved".into())
            .track_focus(&self.focus)
            .w(px(WIDTH))
            .flex()
            .flex_col()
            .child(
                div()
                    .px(px(size::ROW_PAD))
                    .py(px(8.))
                    .child(kit::group_label(&t, "What moved")),
            )
            .child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(number: u32, commit: &str) -> Version {
        Version {
            number,
            commit: commit.into(),
            date: "2026-12-14".into(),
            notes: String::new(),
        }
    }

    #[test]
    fn the_row_names_the_version_or_the_one_it_follows() {
        let all = [v(2, "bbbbbbb"), v(1, "aaaaaaa")];
        assert_eq!(
            row_words(&all, "0.0.1+aaaaaaa"),
            "Ahjo 1, deployed 2026-12-14."
        );
        assert_eq!(
            row_words(&all, "0.0.1+fffffff"),
            "A build after Ahjo 2, not deployed as a version."
        );
        assert_eq!(
            row_words(&[], "0.0.1+fffffff"),
            "A build from before versions were counted."
        );
    }
}
