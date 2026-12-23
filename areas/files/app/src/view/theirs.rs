//! A file changed on disk under an unsaved edit, drawn as the changes view
//! draws: their lines in the file, and the two sides to pick from where
//! both changed the same lines.
use super::diffs::{WASH, line, line_box, number, number_width, text_cell};
use super::*;
use crate::open::Seeing;
use crate::store::merge::{Row, Side, Sign};
use ahjo_app_kit::theme::{FAMILY, alpha};
use std::rc::Rc;

impl FilesPage {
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
                        theirs_row(&t, row, words, digits, text, cx)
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

fn theirs_row(
    t: &Theme,
    row: &Row,
    words: Div,
    digits: usize,
    text: f32,
    cx: &mut Context<FilesPage>,
) -> AnyElement {
    let (sign, wash) = match row.sign {
        Sign::Came => ("+", Some(t.done)),
        Sign::Gone => ("-", Some(t.error)),
        _ => ("", None),
    };
    let nothing = match row.sign {
        Sign::Nothing(Side::Theirs) => Some("Taken out on disk"),
        Sign::Nothing(Side::Mine) => Some("Taken out by you"),
        _ => None,
    };
    let offer = row.offers.map(|side| {
        let (label, id) = match side {
            Side::Theirs => ("Keep theirs", "keep-theirs"),
            Side::Mine => ("Keep mine", "keep-mine"),
        };
        let piece = row.piece;
        div()
            .id((id, piece))
            .debug_selector(move || format!("{id}-{piece}"))
            .flex_none()
            .px(px(size::HEAD_PAD))
            .text_color(t.accent)
            .cursor_pointer()
            .hover(|s| s.text_color(t.text))
            .child(label)
            .on_click(cx.listener(move |p, _, _, cx| p.pick_side(piece, side, cx)))
    });
    line_box(text)
        .min_h(px(line(text)))
        .when_some(wash, |d, c| d.bg(alpha(c, WASH)))
        .text_color(t.text)
        .child(number(t, row.number, digits, text))
        .child(
            div()
                .flex_none()
                .w(px(size::HEAD_PAD))
                .text_color(wash.unwrap_or(t.dim))
                .child(sign),
        )
        .child(match nothing {
            Some(words) => div().flex_1().min_w_0().text_color(t.dim).child(words),
            None => words.when(row.sign == Sign::Left, |d| {
                d.opacity(ahjo_app_kit::theme::fade::IDLE)
            }),
        })
        .children(offer)
        .into_any_element()
}
