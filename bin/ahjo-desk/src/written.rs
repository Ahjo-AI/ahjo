//! A file of words attached to an ask (Markdown or plain text), read on
//! the same paper as the ask's document. It takes no marks: his words
//! about it go in the answer.

use crate::app::{DeskApp, Item, Pic};
use crate::menus::Target;
use crate::model::Ask;
use crate::sheet;
use crate::stage::{caption, quiet};
use crate::tokens::{self, paper as P};
use ahjo_app_kit::popup::OpensPopup;
use ahjo_app_kit::theme::{FAMILY, Theme, alpha, rgb, size};
use ahjo_app_kit::widgets::markdown::{self, Block};
use ahjo_app_kit::widgets::{pane, select};
use gpui::{AnyElement, Context, MouseButton, div, prelude::*, px};
use std::rc::Rc;

/// The most the app sets on a sheet, all of it on every frame it shows:
/// some forty thousand words. A longer file is the browser's.
const MOST: usize = 256 * 1024;

pub struct Written {
    /// The file's words, line ends as LF.
    pub source: String,
    /// What Markdown sets; none for plain text, which stands as it is.
    blocks: Option<Vec<Block>>,
}

impl Written {
    /// The file `name`: Markdown set as such, plain text as it stands.
    pub fn read(name: &str, bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MOST {
            return Err(format!(
                "{name} is too long to read here: open it in the browser"
            ));
        }
        let text = std::str::from_utf8(bytes)
            .map_err(|_| format!("{name} is not UTF-8 text: open it in the browser"))?;
        let source = text.trim_start_matches('\u{feff}').replace("\r\n", "\n");
        let plain = name.to_ascii_lowercase().ends_with(".txt");
        let blocks = (!plain).then(|| markdown::parse(&source));
        Ok(Self { source, blocks })
    }
}

/// The theme as it reads on the paper, whose inks are its own whatever
/// the theme.
fn on_paper(t: &Theme) -> Theme {
    let k = sheet::inks();
    let mut paper = t.clone();
    paper.text = k.ink;
    paper.text2 = k.soft;
    paper.dim = k.soft;
    paper.divider = k.rule;
    paper.surface = alpha(k.ink, 0.05);
    paper.accent = rgb(P::LINK);
    paper.selection = alpha(rgb(P::NEW), P::NEW_WASH);
    paper.ty.read = P::TEXT;
    paper
}

impl DeskApp {
    /// The attached text in front, on its sheet.
    pub(crate) fn written_surface(
        &mut self,
        t: &Theme,
        ask: &Ask,
        desk: usize,
        item: &Item,
        rec: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.text_in_front(desk, ask, &item.media);
        let words = match self.text(desk, ask, &item.media, cx) {
            Some(Pic::Written(w)) => w.clone(),
            Some(Pic::Failed(why)) => return quiet(why.clone(), t.error),
            _ => return quiet("Fetching the document".into(), t.dim),
        };
        if words.source.trim().is_empty() {
            return quiet("The document is empty".into(), t.dim);
        }
        let paper = on_paper(t);
        let me = cx.weak_entity();
        let look = markdown::Look {
            t: &paper,
            refs: false,
            // A link to a file beside this one leads nowhere from the desk.
            on_link: Some(Rc::new(move |to, _, cx| {
                if to.starts_with("https://") || to.starts_with("http://") {
                    return cx.open_url(to);
                }
                let said = format!("{to} is not a web address, so it does not open from here");
                let _ = me.update(cx, |app, cx| app.toast(said, cx));
            })),
            select: Some(self.written.clone()),
        };
        let set = match &words.blocks {
            Some(blocks) => markdown::render(&look, "written", blocks).into_any_element(),
            None => {
                let mut select = self.written.borrow_mut();
                select.begin();
                // A tab has no width of its own on the sheet.
                let source = words.source.replace('\t', "    ");
                div()
                    .font_family(FAMILY)
                    .text_size(px(size::TEXT))
                    .text_color(paper.text)
                    .child(select.linked(source, vec![], "\n", paper.selection, paper.accent))
                    .into_any_element()
            }
        };
        let page = div()
            .debug_selector(|| "written".into())
            .w_full()
            .max_w(px(P::WIDTH))
            .px(px(P::PAD_X))
            .py(px(P::PAD_Y))
            .bg(sheet::inks().paper)
            .border_1()
            .border_color(rgb(P::EDGE))
            .rounded(px(P::CORNER))
            .shadow_lg()
            .cursor_text()
            .child(set);
        let column = div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(tokens::GAP))
            .pb(px(tokens::PAD))
            .children(caption(t, item, rec))
            .child(page);
        // What is selected takes the keyboard from his words, so Ctrl+C
        // copies it.
        let column = select::track(column, &self.written, cx.entity_id(), |_, _| {})
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|app, _, window, cx| {
                    if !app.written.borrow().selection.is_empty() && !app.focus.is_focused(window) {
                        window.focus(&app.focus, cx);
                    }
                }),
            )
            .on_popup(MouseButton::Right, DeskApp::on_right(Target::Written, cx));
        let room = pane::scroll("written-room")
            .debug_selector(|| "written-room".into())
            .track_scroll(&self.written_scroll)
            .size_full()
            .bg(t.bg)
            .px(px(tokens::PAD))
            .pt(px(tokens::PAD))
            .child(column);
        div().size_full().child(room).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn markdown_is_set_plain_text_stands_as_it_is_and_the_rest_says_why() {
        let md =
            Written::read("Notes.MD", b"\xef\xbb\xbf# Title\r\n\r\nWords\r\nwrap.\r\n").unwrap();
        assert_eq!(
            md.blocks,
            Some(vec![
                Block::Heading(1, "Title".into()),
                Block::Paragraph("Words wrap.".into())
            ])
        );
        let txt = Written::read("a.txt", b"# not a title\r\n  kept\r\n").unwrap();
        assert_eq!(txt.blocks, None);
        assert_eq!(txt.source, "# not a title\n  kept\n");
        assert!(Written::read("a.txt", &[0xff, 0xfe, 0]).is_err());
        assert!(Written::read("a.md", &vec![b'a'; MOST + 1]).is_err());
    }
}
