//! Views on the number keys and the layout's own menus: keeping and
//! recalling an arrangement (Ctrl+Shift+1 to 9, as an RTS keeps control
//! groups), the views on the tab bar, and what a window's menu offers for
//! the window: a new session, split, maximize, close.

use super::page::{Act, Acts, Terminals};
use crate::store::layout::Side;
use crate::store::views::VIEW_KEYS;
use crate::store::workspace::{Arrange, MAX_WINDOWS, Workspace};
use crate::theme::{size, theme};
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::OpensPopup;
use ahjo_app_kit::widgets::kit;

use gpui::{AnyElement, Context, MouseButton, div, prelude::*, px};

/// A view's shortcut, by its name in `keys.toml`.
pub fn view_id(key: u8) -> String {
    format!("view.{key}")
}

/// The keys a view is kept on, or its number where it has none.
fn view_keys(key: u8, cx: &gpui::App) -> String {
    ahjo_app_kit::keys_file::hint(&view_id(key), cx).unwrap_or_else(|| format!("View {key}"))
}

/// The rows of a window's menu that act on the window: a new session in
/// it, a split beside it, filling the tab with it, closing it.
pub fn layout_rows(acts: &Acts, ws: &Workspace, i: usize) -> Vec<MenuRow> {
    let n = ws.windows().len();
    let mut rows = vec![acts.row("New session here", Act::NewSession(i)).key("n")];
    rows.push(if n >= MAX_WINDOWS {
        MenuRow::note("Split").refused("Eight windows is the most a tab holds.")
    } else {
        let sides = [
            ("Right", Side::Right),
            ("Below", Side::Bottom),
            ("Left", Side::Left),
            ("Above", Side::Top),
        ]
        .into_iter()
        .map(|(label, side)| acts.row(label, Act::Split(i, side)))
        .collect();
        MenuRow::sub("Split", None, sides)
    });
    if n > 1 {
        let filling = ws.maximized() == Some(i);
        rows.push(
            acts.row(
                if filling { "Restore" } else { "Maximize" },
                Act::Maximize(i),
            )
            .hint("Double-click its head"),
        );
    }
    let close = acts.row("Close window", Act::CloseWindow(i));
    let held = ws.windows().get(i).is_some_and(|w| !w.is_empty());
    rows.push(match (n > 1, held) {
        (false, _) => close.refused("A tab keeps one window."),
        (true, true) => close.hint("Its sessions keep running"),
        (true, false) => close,
    });
    rows
}

/// The tab menu's rows for its layout: how its windows are arranged.
pub fn arrange_rows(acts: &Acts) -> Vec<MenuRow> {
    vec![
        acts.row("Side by side", Act::Arrange(Arrange::Row)),
        acts.row("Stacked", Act::Arrange(Arrange::Column)),
        acts.row("Grid", Act::Arrange(Arrange::Grid)),
        MenuRow::rule(),
        acts.row("Even sizes", Act::EvenOut),
    ]
}

/// The views menu: each kept view to recall, then the numbers to keep the
/// arrangement on screen on, then renaming and deleting.
pub fn views_menu(acts: &Acts, ws: &Workspace) -> Vec<MenuRow> {
    let mut rows: Vec<MenuRow> = ws
        .views
        .iter()
        .map(|v| {
            acts.row(format!("{}  {}", v.key, v.name), Act::RecallView(v.key))
                .runs_on(view_id(v.key))
        })
        .collect();
    if rows.is_empty() {
        rows.push(MenuRow::note(
            "No views yet. A view keeps this tab's windows and sessions on a number of its own.",
        ));
    }
    let keep = (1..=VIEW_KEYS)
        .map(|k| match ws.view(k) {
            Some(v) => acts.row(format!("{k}  replace {}", v.name), Act::SaveView(k)),
            None => acts
                .row(format!("{k}  free"), Act::SaveView(k))
                .runs_on(view_id(k)),
        })
        .collect();
    rows.push(MenuRow::rule());
    rows.push(MenuRow::sub("Keep this tab as view", None, keep));
    if !ws.views.is_empty() {
        let rename = (ws.views.iter())
            .map(|v| acts.row(format!("{}  {}", v.key, v.name), Act::RenameView(v.key)))
            .collect();
        let delete = (ws.views.iter())
            .map(|v| {
                acts.row(format!("{}  {}", v.key, v.name), Act::DeleteView(v.key))
                    .danger()
            })
            .collect();
        rows.push(MenuRow::sub("Rename view", None, rename));
        rows.push(MenuRow::sub("Delete view", None, delete));
    }
    rows
}

/// One view's own menu, from its chip on the tab bar.
fn view_menu(acts: &Acts, key: u8) -> Vec<MenuRow> {
    vec![
        acts.row("Show", Act::RecallView(key)).runs_on(view_id(key)),
        acts.row("Replace with this tab", Act::SaveView(key)),
        acts.row("Rename…", Act::RenameView(key)),
        MenuRow::rule(),
        acts.row("Delete view", Act::DeleteView(key)).danger(),
    ]
}

impl Terminals {
    /// A view's number key was pressed: a kept view comes back; a free
    /// number keeps the arrangement on screen, named after its sessions.
    pub fn view_key(&mut self, key: u8, cx: &mut Context<Self>) {
        if self.settings.workspace.view(key).is_some() {
            self.recall_view(key, cx);
        } else {
            self.keep_view(key, None, cx);
        }
    }

    pub fn keep_view(&mut self, key: u8, name: Option<&str>, cx: &mut Context<Self>) {
        let replaced = self.settings.workspace.view(key).is_some();
        if let Some(name) = self.settings.workspace.save_view(key, name) {
            let text = if replaced {
                format!("View {key} ({name}) now keeps this tab")
            } else {
                format!(
                    "Kept this tab as view {key} ({name}): {} brings it back",
                    view_keys(key, cx)
                )
            };
            self.report(&text, false, None);
            self.save(cx);
        }
        cx.notify();
    }

    pub fn recall_view(&mut self, key: u8, cx: &mut Context<Self>) {
        if self.settings.workspace.view(key).is_none() {
            return;
        }
        for p in self.window_panes().into_iter().flatten() {
            self.fleet.release(&p.node, p.pane);
        }
        self.histories.clear();
        if let Some(name) = self.settings.workspace.recall_view(key) {
            self.report(&format!("View {key}: {name}"), false, None);
        }
        self.host.show(cx);
        self.sync(cx);
        self.save(cx);
        cx.notify();
    }

    /// The kept views on the tab bar, beside the Sessions tabs: a click
    /// shows one, a right click opens its menu. With none kept, one quiet
    /// word opens the views menu.
    pub(super) fn render_views(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx).clone();
        let mut strip = div()
            .id("views")
            .debug_selector(|| "views".into())
            .flex_none()
            .flex()
            .items_center()
            .gap(px(2.))
            .pl(px(6.))
            .ml(px(4.))
            .border_l_1()
            .border_color(t.divider);
        for v in &self.settings.workspace.views {
            let key = v.key;
            strip = strip.child(
                div()
                    .id(("view", key as usize))
                    .debug_selector(move || format!("view-{key}"))
                    .flex_none()
                    .max_w(px(160.))
                    .h(px(24.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .rounded(px(size::RADIUS))
                    .cursor_pointer()
                    .text_size(px(size::SMALL))
                    .text_color(t.text2)
                    .hover(|d| d.bg(t.surface).text_color(t.text))
                    .child(
                        div()
                            .flex_none()
                            .px(px(4.))
                            .rounded(px(size::RADIUS_SMALL))
                            .border_1()
                            .border_color(t.divider)
                            .text_color(t.dim)
                            .child(key.to_string()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(v.name.clone()),
                    )
                    .tooltip(kit::tip(format!(
                        "{} · right-click to replace, rename or delete",
                        view_keys(key, cx)
                    )))
                    .on_click(cx.listener(move |s, _, _, cx| s.recall_view(key, cx)))
                    .on_popup(
                        MouseButton::Right,
                        self.press_opens_menu(move |s, _| view_menu(&s.acts(), key)),
                    ),
            );
        }
        // With no views saved there is nothing to recall; saving the
        // first is in the tab's menu, so no word stands here for it.
        if self.settings.workspace.views.is_empty() {
            return strip.into_any_element();
        }
        strip
            .child(
                div()
                    .id("views-menu")
                    .debug_selector(|| "views-menu".into())
                    .flex_none()
                    .px(px(6.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .hover(|d| d.text_color(t.text))
                    // No tooltip: it would land over the menu a quick
                    // click opens, and the menu names the keys itself.
                    .child("…")
                    .on_popup(
                        MouseButton::Left,
                        self.press_opens_menu(|s, _| views_menu(&s.acts(), &s.settings.workspace)),
                    ),
            )
            .into_any_element()
    }

    /// Naming a view, in its popup where the menu stood.
    pub(super) fn render_view_name(
        &mut self,
        key: u8,
        rename: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let t = theme(cx).clone();
        let note = if rename {
            "Enter renames · Esc cancels".to_string()
        } else {
            format!(
                "Enter keeps this tab's windows and sessions · {} brings them back · Esc cancels",
                view_keys(key, cx)
            )
        };
        Some(
            div()
                .debug_selector(|| "view-name".into())
                .w(px(300.))
                .p(px(10.))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(kit::label(&t, format!("View {key}")))
                .child(self.view_name.clone())
                .child(kit::note(&t, note, Some(t.dim)))
                .into_any_element(),
        )
    }

    /// The focused window's menu, from the keyboard (Ctrl+Shift+E): its session's
    /// with the layout's rows, or the layout's alone.
    pub fn focused_menu(&mut self, cx: &mut Context<Self>) {
        let ws = &self.settings.workspace;
        let i = ws.focus;
        let items = match ws.shown(i).map(|b| b.key.clone()) {
            Some(key) => self.session_menu(i, &key),
            None => layout_rows(&self.acts(), ws, i),
        };
        // Hanging from the window's head.
        let head = self.heads[i].clone();
        self.menu_when_drawn(head, items, None, "the window's head", cx);
    }
}
