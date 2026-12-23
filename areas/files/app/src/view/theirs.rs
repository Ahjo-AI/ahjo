//! A file changed on disk under an unsaved edit, drawn as the changes view
//! draws: their lines in the file, and the two sides to pick from where
//! both changed the same lines.
use super::*;
use crate::open::{ON_DISK, Seeing};
use ahjo_app_kit::theme::FAMILY;
use ahjo_app_kit::widgets::merge::{
    self, Choice, OnChoice,
    rows::{number_width, text_cell},
};
use std::rc::Rc;

impl FilesPage {
    /// What a press in the view or on the line over it does.
    pub(super) fn on_theirs(&self, cx: &mut Context<Self>) -> OnChoice {
        let me = cx.entity().downgrade();
        Rc::new(move |choice, w, cx| {
            let _ = me.update(cx, |p, cx| match choice {
                Choice::Pick(piece, side) => p.pick_side(piece, side, cx),
                Choice::SaveBoth => p.save_both(w, cx),
                Choice::Overwrite => p.settle_conflict(crate::open::Write::Overwrite, w, cx),
                Choice::KeepEditing => p.cancel_conflict(w, cx),
            });
        })
    }

    /// The way to the next change on disk and the one before, while the
    /// file is too long to see whole.
    pub(super) fn theirs_steps(
        &self,
        t: &Theme,
        seeing: &Seeing,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let long = f32::from(self.diff_scroll.0.borrow().base_handle.max_offset().y) > 0.;
        if !long || seeing.stops.len() < 2 {
            return None;
        }
        let at = self.opened.as_ref().map_or(0, |o| o.diff_at);
        let step = |id: &'static str, label: &'static str, tip: &'static str, forward: bool| {
            pane::act(t, id, label)
                .debug_selector(move || id.into())
                .tooltip(kit::tip(tip))
                .on_click(cx.listener(move |p, _, _, cx| p.step_theirs(forward, cx)))
        };
        Some(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(size::HEAD_GAP / 2.))
                .child(pane::meta(
                    t,
                    format!("{} of {}", at + 1, seeing.stops.len()),
                    None,
                ))
                .child(step(
                    "files-theirs-back",
                    "\u{2191}",
                    "Previous change (Shift+N)",
                    false,
                ))
                .child(step(
                    "files-theirs-next",
                    "\u{2193}",
                    "Next change (N)",
                    true,
                )),
        )
    }

    pub(super) fn theirs_view(&self, seeing: Rc<Seeing>, cx: &mut Context<Self>) -> AnyElement {
        let text = self.code_text(cx);
        let digits = seeing.rows.len().to_string().len().max(3);
        let longest = seeing
            .rows
            .iter()
            .map(|r| r.text.chars().count() + 3 * r.text.matches('\t').count())
            .max()
            .unwrap_or(0) as f32;
        let room =
            self.theirs_room.get().unwrap_or(0.) - number_width(digits, text) - size::HEAD_PAD;
        let most_left = (longest * ADVANCE * text + size::PAD - room).max(0.);
        let left = self.diff_left.get().min(most_left);
        self.diff_left.set(left);
        let on = self.on_theirs(cx);
        let list = pane::long_list(
            "files-theirs-rows",
            seeing.rows.len(),
            &self.diff_scroll,
            cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                let t = theme(cx).clone();
                range
                    .filter_map(|i| Some((i, seeing.rows.get(i)?)))
                    .map(|(i, row)| {
                        let paint = seeing.lang.zip(seeing.carries.get(i).copied());
                        let words = text_cell(&t, &row.text, paint, left);
                        merge::code_row(&t, row, words, digits, text, ON_DISK, &on)
                    })
                    .collect()
            }),
        )
        .size_full();
        div()
            .id("files-theirs")
            .debug_selector(|| "files-theirs".into())
            .track_focus(&self.theirs_focus)
            .on_key_down(cx.listener(Self::theirs_key))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .font_family(FAMILY)
            .text_size(px(text))
            .child(measure(self.theirs_room.clone()))
            .child(self.sideways(text, most_left, cx))
            .child(div().flex_1().min_h_0().child(list))
            .into_any_element()
    }
}
