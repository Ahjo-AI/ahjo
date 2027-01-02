//! The names of the user's panels, at the right of the app's bar, and what
//! is done with them: a press shows the panel or hides it, the plus makes
//! one, and a right click renames it or takes it away. Where the bar has no
//! room for them, the shown one's name stands for all and lists them. A
//! panel with nothing standing on the page shown lists what can be opened
//! in it.

use crate::shell::Shell;
use ahjo_app_kit::hub::SideOn;
use ahjo_app_kit::keys_file;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::panel::Panel;
use ahjo_app_kit::panels::{NamedPanel, PanelId};
use ahjo_app_kit::popup::OpensPopup;
use ahjo_app_kit::theme::{Theme, size};
use ahjo_app_kit::widgets::inline_edit::{InlineEdit, InlineEditEvent};
use ahjo_app_kit::widgets::{kit, pane};
use gpui::{AnyElement, Context, Entity, Focusable, MouseButton, Window, div, prelude::*, px};

/// A name's words give way in the middle past this many letters.
const LABEL: usize = 20;
/// The field a name is typed in.
const FIELD: f32 = 120.;
/// The room either side of the names on the bar.
const MARGIN: f32 = 8.;
/// What follows the name that stands for all of them.
const LIST: &str = " \u{25be}";
/// The room of the dot after a name, where something new waits.
const NEWS: f32 = size::DOT + size::HEAD_GAP;
const PLUS: &str = "+";

/// The shortcut that shows and hides the panel.
pub(crate) const KEY: &str = "app.panel";

impl Shell {
    fn names(&self, cx: &Context<Self>) -> Vec<(PanelId, String)> {
        let panels = self.hub.read(cx).panels.all().iter();
        panels
            .map(|p| (p.id(), pane::middle(p.name(), LABEL)))
            .collect()
    }

    /// The room the names take on the bar, each with its own, and with one
    /// that stands for all. That one is as wide whichever is shown, so no
    /// page's tab moves as it changes.
    pub(crate) fn names_widths(&self, window: &mut Window, cx: &Context<Self>) -> [f32; 2] {
        let part = |words: &str, window: &mut Window| {
            Self::words_w(window, words) + kit::JOINED_PAD * 2. + 1.
        };
        let names = self.names(cx).into_iter();
        let each: Vec<f32> = names
            .map(|(id, name)| match self.naming == Some(id) {
                true => FIELD,
                false => {
                    part(&name, window)
                        + if self.hub.read(cx).has_news(id) {
                            NEWS
                        } else {
                            0.
                        }
                }
            })
            .collect();
        let ends = part(PLUS, window) + 1. + MARGIN * 2.;
        let all = each.iter().sum::<f32>() + ends;
        if each.len() == 1 {
            return [all, all];
        }
        let mut panels = self.names(cx).into_iter();
        let news = if panels.any(|(id, _)| self.hub.read(cx).has_news(id)) {
            NEWS
        } else {
            0.
        };
        let one = each.iter().copied().fold(0., f32::max);
        [all, one + news + Self::words_w(window, LIST) + ends]
    }

    /// The names on the bar: each, or, to `fold` them, the shown one's.
    pub(crate) fn render_names(
        &mut self,
        fold: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let page = self.shown_page().unwrap_or_default();
        let hub = self.hub.read(cx);
        let current = hub.panels.current().id();
        let is_shown = hub.panel().tabs_stand_open(page);
        let mut names = self.names(cx);
        // One name for all has the mark of any.
        let any_news = fold && names.iter().any(|(id, _)| hub.has_news(*id));
        if fold {
            names.retain(|(id, _)| *id == self.naming.unwrap_or(current));
        }
        let mut row = kit::joined(t).debug_selector(|| "panel-names".into());
        for (id, name) in names {
            if self.naming == Some(id) {
                let field = div().w(px(FIELD)).child(self.name_edit.clone());
                row = row.child(field.debug_selector(|| "panel-name-field".into()));
                continue;
            }
            let is_shown = is_shown && id == current;
            let has_news = any_news || self.hub.read(cx).has_news(id);
            let words = if fold {
                format!("{name}{LIST}")
            } else {
                name.clone()
            };
            let whole = self.hub.read(cx).panels.get(id);
            let whole = whole.map_or(name, |p| p.name().to_owned());
            let tip = match (fold, id == current) {
                (true, _) => "Every panel".to_owned(),
                (_, true) => {
                    let act = if is_shown && !has_news {
                        "Hide"
                    } else {
                        "Show"
                    };
                    keys_file::with_hint(&format!("{act} {whole}"), KEY, cx)
                }
                _ => format!("Show {whole}"),
            };
            let tip = match has_news {
                true => format!("{tip}: something new waits"),
                false => tip,
            };
            let menu = self
                .host
                .menu_from(cx.weak_entity(), move |s, _, cx| s.name_menu(id, cx));
            let part = kit::joined_part(t, ("panel-name", id), words, is_shown)
                .debug_selector(move || format!("panel-name-{id}"))
                .tooltip(kit::tip(tip))
                .on_popup(MouseButton::Right, menu)
                .when(has_news, |d| {
                    let dot = kit::waiting_dot(t).ml(px(size::HEAD_GAP));
                    d.child(dot.debug_selector(move || format!("panel-news-{id}")))
                });
            row = row.child(if fold {
                let list = self
                    .host
                    .menu_from(cx.weak_entity(), |s, _, cx| s.names_menu(cx));
                part.on_popup(MouseButton::Left, list)
            } else {
                part.on_click(cx.listener(move |s, _, window, cx| s.press_panel(id, window, cx)))
            });
        }
        let plus = kit::joined_part(t, "panel-add", PLUS, false)
            .border_r_0()
            .debug_selector(|| "panel-add".into())
            .tooltip(kit::tip("New panel"))
            .on_click(cx.listener(|s, _, window, cx| s.new_panel(window, cx)));
        div()
            .flex_none()
            .px(px(MARGIN))
            .flex()
            .items_center()
            .child(row.child(plus))
            .into_any_element()
    }

    /// Every panel, the shown one checked.
    fn names_menu(&self, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let page = self.shown_page().unwrap_or_default();
        let hub = self.hub.read(cx);
        let shown = hub.panel().tabs_stand_open(page);
        let shown = shown.then(|| hub.panels.current().id());
        let panels = hub.panels.all().iter();
        let row = |p: &NamedPanel| {
            let (me, id) = (cx.weak_entity(), p.id());
            MenuRow::new(p.name(), move |window, cx| {
                let _ = me.update(cx, |s, cx| s.press_panel(id, window, cx));
            })
            .checked(shown == Some(id))
        };
        panels.map(row).collect()
    }

    fn name_menu(&self, id: PanelId, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let (rename, remove) = (cx.weak_entity(), cx.weak_entity());
        let mut rows = vec![
            MenuRow::new("Rename", move |window, cx| {
                let _ = rename.update(cx, |s, cx| s.name_panel(id, window, cx));
            })
            .key("r"),
        ];
        // There is always one, for what is opened next.
        if self.hub.read(cx).panels.all().len() > 1 {
            rows.push(
                MenuRow::new("Remove", move |window, cx| {
                    let _ = remove.update(cx, |s, cx| s.remove_panel(id, window, cx));
                })
                .key("m"),
            );
        }
        rows
    }

    /// Shows panel `id`, or hides it where it shows. What is there for one
    /// act goes as when the panel hides; one that refuses keeps its place.
    /// What waits out of view shows first.
    pub(crate) fn press_panel(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        // A name being typed is kept: the press leaves the keyboard in it.
        self.name_edit.update(cx, |e, cx| e.commit(cx));
        let page = self.shown_page().unwrap_or_default();
        let hub = self.hub.read(cx);
        let is_current = hub.panels.current().id() == id;
        if let Some(held) = hub.held_panel().filter(|_| is_current).cloned() {
            self.hub.update(cx, |h, cx| {
                h.go_to_panel(id, cx);
                h.show_panel(held, cx);
            });
        } else if is_current && hub.panel().tabs_stand_open(page) {
            self.put_panel_away(window, cx);
        } else if is_current || self.close_passing(window, cx) {
            self.hub.update(cx, |h, cx| h.go_to_panel(id, cx));
        }
    }

    /// Makes a panel, shows it and has its name typed in place.
    fn new_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_passing(window, cx) {
            let id = self.hub.update(cx, |h, cx| h.add_panel(cx));
            self.name_panel(id, window, cx);
        }
    }

    fn name_panel(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(name) = self
            .hub
            .read(cx)
            .panels
            .get(id)
            .map(|p| p.name().to_owned())
        else {
            return;
        };
        // One being typed is kept, as when the keyboard leaves it.
        self.name_edit.update(cx, |e, cx| e.commit(cx));
        let edit = self.name_edit.clone();
        // Once what the commit says is heard, and the menu it came from has
        // given the keyboard back.
        cx.defer_in(window, move |s, window, cx| {
            s.naming = Some(id);
            edit.update(cx, |e, cx| e.start(&name, window, cx));
            cx.notify();
        });
    }

    /// The name was typed, or left as it was.
    pub(crate) fn named(
        &mut self,
        edit: &Entity<InlineEdit>,
        ev: &InlineEditEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(id) = self.naming.take() else {
            return;
        };
        if let InlineEditEvent::Committed(name) = ev {
            self.hub.update(cx, |h, cx| h.rename_panel(id, name, cx));
        }
        // The field goes with the keyboard in it.
        if edit.focus_handle(cx).is_focused(window) {
            self.refocus(window, cx);
        }
        cx.notify();
    }

    /// Takes panel `id` away with its tabs. One that holds unsaved work
    /// shows and asks, and the panel stays.
    fn remove_panel(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        let hub = self.hub.read(cx);
        let Some(panel) = hub.panels.get(id) else {
            return;
        };
        let is_current = hub.panels.current().id() == id;
        let tabs = panel.parts().parts().iter().flat_map(|p| p.contents());
        let goes = |p: &&Panel| !hub.panels.is_beside(id, &p.name);
        let going: Vec<Panel> = tabs.filter(goes).cloned().collect();
        let asks = going.iter().find(|p| !p.may_close(window, cx));
        // What is there for one act closes with the panel it stands in, or
        // to let what asks be seen.
        if (is_current || asks.is_some()) && !self.close_passing(window, cx) {
            return;
        }
        let Some(asks) = asks else {
            self.hub.update(cx, |h, cx| h.drop_panel(id, cx));
            return going.iter().for_each(|p| p.closed(cx));
        };
        if asks.on == SideOn::OwnPage {
            self.show_id(asks.page, window, cx);
        }
        if !is_current {
            self.hub.update(cx, |h, cx| h.go_to_panel(id, cx));
        }
        self.show_panel_tab(&asks.name, window, cx);
    }

    /// What a panel with nothing standing on the page shown has: what can be
    /// opened in it with its keys, over the theme's raven where it is `high`
    /// enough for one.
    pub(crate) fn render_offers(
        &mut self,
        is_high: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let offers = self.panel_offers(None, cx);
        let rows = offers.into_iter().enumerate().map(|(i, offer)| {
            let keys = offer.keys_shown(cx);
            let selector = format!("panel-offer-{}", offer.label);
            pane::row(t, ("panel-offer", i), false)
                .debug_selector(move || selector.clone())
                .child(pane::cell(offer.label.clone()))
                .children(keys.map(|keys| pane::meta(t, keys, None)))
                .when_some(offer.run, |d, run| {
                    d.on_click(move |_, window, cx| run(window, cx))
                })
        });
        let rows: Vec<AnyElement> = rows.map(IntoElement::into_any_element).collect();
        div()
            .id("panel-offers")
            .debug_selector(|| "panel-offers".into())
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .pt(px(size::ROW_INSET))
            .children(rows)
            .when(is_high, |d| {
                let raven = div().flex_1().flex().items_end().justify_center();
                d.child(raven.pb(px(size::PAD)).child(pane::raven(t)))
            })
            .into_any_element()
    }
}
