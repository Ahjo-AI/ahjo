//! The panel's tabs: the row of what is open in it, what closes a tab, the
//! list of those that do not fit, and the plus that lists what can be
//! opened.

use crate::shell::Shell;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::panel::Panel;
use ahjo_app_kit::popup::OpensPopup;
use ahjo_app_kit::theme::{Theme, size};
use ahjo_app_kit::widgets::{kit, pane};
use gpui::{
    AnyElement, ClickEvent, Context, MouseButton, SharedString, Window, div, prelude::*, px,
};

/// A tab's words give way in the middle past this many letters.
const LABEL: usize = 24;

impl Shell {
    /// The contents open in the panel that stand on the page shown, in the
    /// order of their tabs.
    fn panel_contents(&self, cx: &Context<Self>) -> Vec<Panel> {
        let page = self.shown_page().unwrap_or_default();
        let parts = self.hub.read(cx).panel.parts();
        parts
            .iter()
            .flat_map(|p| p.tabs_on(page).cloned())
            .collect()
    }

    pub(crate) fn panel_tabs(
        &mut self,
        shown: &Panel,
        width: f32,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.panel_contents(cx);
        let at = open.iter().position(|p| p.name == shown.name);
        let past = self.tabs_out_of_sight(open.len());
        // The tab shown is brought into sight when it or the row's width
        // changes, not held there: the row can be scrolled.
        let now = Some((shown.name.clone(), width, past > 0));
        if self.panel_tab_was != now {
            self.panel_tab_was = now;
            if let Some(at) = at {
                self.panel_scroll.scroll_to_item(at);
                // That goes by the row as last drawn: once more when it is
                // drawn at its new width.
                let me = cx.weak_entity();
                cx.defer(move |cx| {
                    let _ = me.update(cx, |s, cx| {
                        s.panel_scroll.scroll_to_item(at);
                        cx.notify();
                    });
                });
            }
        }
        let mut row = pane::scroll_x("panel-tabs")
            .debug_selector(|| "panel-tabs".into())
            .flex_1()
            .items_stretch()
            .track_scroll(&self.panel_scroll);
        for panel in &open {
            row = row.child(self.panel_tab(panel, panel.name == shown.name, t, cx));
        }
        let me = cx.weak_entity();
        let acts = div()
            .flex_none()
            .flex()
            .items_center()
            .when(past > 0, |d| {
                d.child(
                    pane::act(t, "panel-open-list", format!("{past} \u{25be}"))
                        .debug_selector(|| "panel-open-list".into())
                        .tooltip(kit::tip("Every tab"))
                        .on_popup(
                            MouseButton::Left,
                            self.host.menu_from(me.clone(), |s, _, cx| s.panel_list(cx)),
                        ),
                )
            })
            .child(
                pane::act(t, "panel-plus", "+")
                    .debug_selector(|| "panel-plus".into())
                    .tooltip(kit::tip("Open in the panel"))
                    .on_popup(
                        MouseButton::Left,
                        self.host
                            .menu_from(me.clone(), |s, _, cx| s.panel_offers(cx)),
                    ),
            );
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .items_stretch()
            .child(row)
            .child(acts)
            .into_any_element()
    }

    /// How many of the `n` tabs the row did not wholly show when it was
    /// last drawn.
    fn tabs_out_of_sight(&self, n: usize) -> usize {
        let row = self.panel_scroll.bounds();
        // Where each tab lies before the row is scrolled.
        let scrolled = self.panel_scroll.offset().x;
        (0..n)
            .filter_map(|i| self.panel_scroll.bounds_for_item(i))
            .map(|tab| (tab.left() + scrolled, tab.right() + scrolled))
            .filter(|(left, right)| *left < row.left() - px(1.) || *right > row.right() + px(1.))
            .count()
    }

    fn panel_tab(
        &self,
        panel: &Panel,
        active: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = panel.name.clone();
        let label = panel.label(cx);
        let preview = self.hub.read(cx).panel.is_preview(&name);
        let group = SharedString::from(format!("panel-tab-{name}"));
        let selector = group.to_string();
        let (show, close, middle, menu) = (name.clone(), name.clone(), name.clone(), name.clone());
        kit::tab(t, group.clone(), active, cx)
            .group(group.clone())
            .debug_selector(move || selector.clone())
            .when(active, |d| d.bg(t.surface))
            .tooltip(kit::tip(label.clone()))
            .child(
                div()
                    .when(preview, |d| {
                        d.italic().debug_selector(|| "panel-tab-italic".into())
                    })
                    .child(pane::middle(&label, LABEL)),
            )
            .child(
                kit::cross(t, format!("panel-tab-close-{name}"))
                    .size(px(size::COUNT))
                    .when(!active, |d| {
                        d.opacity(0.).group_hover(group, |s| s.opacity(1.))
                    })
                    .tooltip(kit::tip("Close (Ctrl+W)"))
                    .on_click(cx.listener(move |s, _, window, cx| {
                        cx.stop_propagation();
                        s.close_panel_tab(&close, window, cx);
                    })),
            )
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |s, _, window, cx| {
                    s.close_panel_tab(&middle, window, cx);
                }),
            )
            .on_popup(
                MouseButton::Right,
                self.host.menu_from(cx.weak_entity(), move |s, _, cx| {
                    s.panel_tab_menu(&menu, cx)
                }),
            )
            .on_click(cx.listener(move |s, e: &ClickEvent, window, cx| {
                if e.click_count() > 1 {
                    s.hub.update(cx, |h, cx| h.keep_panel(&show, cx));
                }
                s.show_panel_tab(&show, window, cx);
            }))
            .into_any_element()
    }

    /// Shows the tab of content `name`, the keyboard in it.
    pub(crate) fn show_panel_tab(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.hub.update(cx, |h, cx| h.select_panel(name, cx));
        if let Some(content) = self.hub.read(cx).panel.get(name).cloned() {
            self.focus_panel(&content, window, cx);
        }
    }

    /// Closes the tab of content `name`, if the content lets it. Whether it
    /// closed.
    pub(crate) fn close_panel_tab(
        &mut self,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(panel) = self.hub.read(cx).panel.get(name).cloned() else {
            return true;
        };
        let closes = panel.may_close(window, cx);
        if closes {
            self.hub.update(cx, |h, cx| h.remove_panel(name, cx));
        } else {
            // What it asks is in its own content.
            self.hub.update(cx, |h, cx| h.select_panel(name, cx));
        }
        closes
    }

    fn panel_tab_menu(&mut self, name: &str, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let me = cx.weak_entity();
        let (one, rest) = (name.to_owned(), name.to_owned());
        let others: Vec<String> = (self.panel_contents(cx).into_iter())
            .map(|p| p.name)
            .filter(|n| *n != rest)
            .collect();
        let mut rows = vec![MenuRow::new("Close", {
            let me = me.clone();
            move |window, cx| {
                let _ = me.update(cx, |s, cx| s.close_panel_tab(&one, window, cx));
            }
        })];
        let page = self.shown_page().unwrap_or_default();
        if self.hub.read(cx).panel.shows(name, page) {
            rows[0] = rows[0].clone().chord("Ctrl+W");
        }
        if self.hub.read(cx).panel.is_preview(name) {
            let (me, name) = (me.clone(), name.to_owned());
            rows.push(MenuRow::new("Keep open", move |_, cx| {
                let _ = me.update(cx, |s, cx| {
                    s.hub.update(cx, |h, cx| h.keep_panel(&name, cx));
                });
            }));
        }
        if !others.is_empty() {
            rows.push(MenuRow::new("Close others", move |window, cx| {
                let _ = me.update(cx, |s, cx| {
                    // Shown first: a panel opened for one tab alone would
                    // hide with it.
                    s.show_panel_tab(&rest, window, cx);
                    // One that asks first is shown asking, and those after
                    // it stay.
                    let _ = others.iter().all(|n| s.close_panel_tab(n, window, cx));
                });
            }));
        }
        rows
    }

    /// Every tab, the one shown checked.
    fn panel_list(&mut self, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let page = self.shown_page().unwrap_or_default();
        let open = self.panel_contents(cx);
        open.into_iter()
            .map(|p| {
                let me = cx.weak_entity();
                let shows = self.hub.read(cx).panel.shows(&p.name, page);
                MenuRow::new(p.label(cx), move |window, cx| {
                    let _ = me.update(cx, |s, cx| s.show_panel_tab(&p.name, window, cx));
                })
                .checked(shows)
            })
            .collect()
    }

    /// What can be opened in the panel, with its keys. What is open already
    /// comes forward as it was left.
    fn panel_offers(&mut self, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let chords = self.chords(cx);
        (chords.into_iter())
            .filter_map(|chord| {
                let (name, label) = chord.opens.clone()?;
                let me = cx.weak_entity();
                let id = chord.id.clone();
                let row = MenuRow::new(label, move |window, cx| {
                    let is_open = me.update(cx, |s, cx| {
                        let is_open = s.hub.read(cx).panel.get(&name).is_some();
                        if is_open {
                            s.show_panel_tab(&name, window, cx);
                        }
                        is_open
                    });
                    if !is_open.unwrap_or_default() {
                        (chord.run)(window, cx);
                    }
                });
                Some(match id {
                    Some(id) => row.runs_on(id),
                    None => row,
                })
            })
            .collect()
    }
}
