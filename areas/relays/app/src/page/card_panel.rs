//! The open card in the window's panel, on the Relays page only: the
//! panel squeezes the board beside it, and its header carries the card's
//! head. Close and Escape put it away once its draft is
//! saved, and a click on the page beside it saves the draft and puts it away.
use super::RelaysPage;
use gpui::{
    AnyElement, Context, KeyDownEvent, Render, Subscription, WeakEntity, Window, div, prelude::*,
};

/// The open card's content in the window's panel.
pub(crate) const CARD: &str = "card";

pub(crate) struct CardPanel {
    page: WeakEntity<RelaysPage>,
    _page_changed: Subscription,
}

impl CardPanel {
    pub(crate) fn new(page: &gpui::Entity<RelaysPage>, cx: &mut Context<Self>) -> Self {
        Self {
            page: page.downgrade(),
            _page_changed: cx.observe(page, |_, _, cx| cx.notify()),
        }
    }
}

impl ahjo_app_kit::panel::PanelView for CardPanel {
    fn label(&self, cx: &gpui::App) -> gpui::SharedString {
        let page = self.page.upgrade();
        page.map_or("Step".into(), |page| page.read(cx).card_label())
    }
    fn head(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.page
            .update(cx, |page, cx| page.editor_head(cx))
            .ok()
            .flatten()
            .unwrap_or_else(|| div().into_any_element())
    }
    fn may_close(&mut self, _: &mut Window, cx: &mut Context<Self>) -> bool {
        self.page
            .update(cx, |page, cx| {
                // The panel says where the keyboard goes next.
                page.close_card(cx);
                !page.is_card_panel_open()
            })
            .unwrap_or(true)
    }
    fn clicked_outside(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        // The keyboard stays where the click put it.
        let _ = self.page.update(cx, |page, cx| page.leave_card(cx));
    }
}

impl Render for CardPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let column = self
            .page
            .update(cx, |page, cx| page.editor_column(cx))
            .ok()
            .flatten();
        div()
            .id("card-panel")
            .debug_selector(|| "card-panel".into())
            .size_full()
            // A field with nothing of its own to undo lets the key go on.
            .on_key_down(cx.listener(|panel, event: &KeyDownEvent, _, cx| {
                let key = &event.keystroke;
                let is_undo = (key.modifiers.control || key.modifiers.platform)
                    && !key.modifiers.shift
                    && key.key == "z";
                if is_undo
                    && (panel.page)
                        .update(cx, |page, cx| page.undo_added(cx))
                        .unwrap_or(false)
                {
                    cx.stop_propagation();
                }
            }))
            .children(column)
    }
}
