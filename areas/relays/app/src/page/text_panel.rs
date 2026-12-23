//! A text with no file of its own, read whole in the window's panel beside
//! the board, as a file opened from the board is: a gate's review, a text
//! output.
use ahjo_app_kit::theme::{size, theme, ty};
use ahjo_app_kit::widgets::pane;
use gpui::{AnyElement, Context, Render, SharedString, Window, div, prelude::*, px};

/// The text's content in the window's panel.
pub(crate) const TEXT: &str = "text";

pub(crate) struct TextPanel {
    title: SharedString,
    text: SharedString,
}

impl TextPanel {
    pub(crate) fn new(title: String, text: String) -> Self {
        Self {
            title: title.into(),
            text: text.into(),
        }
    }
}

impl ahjo_app_kit::panel::PanelView for TextPanel {
    fn label(&self, _: &gpui::App) -> gpui::SharedString {
        self.title.clone()
    }
    fn head(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        pane::title(theme(cx), self.title.clone()).into_any_element()
    }
}

impl Render for TextPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        div()
            .debug_selector(|| "text-panel".into())
            .size_full()
            .flex()
            .flex_col()
            .child(pane::panel_detail(
                t,
                "text-panel-body",
                None,
                div()
                    .font_family(t.ty.reading)
                    .text_size(px(size::NOTE))
                    .line_height(gpui::relative(ty::READ_LEADING))
                    .child(self.text.clone()),
            ))
    }
}
