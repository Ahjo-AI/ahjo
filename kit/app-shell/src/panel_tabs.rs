//! The panel's tabs: the row of what is open in it, what closes a tab, the
//! list of those that do not fit, and the plus that lists what can be
//! opened.

use crate::shell::Shell;
use ahjo_app_kit::kept_panels::Waits;
use ahjo_app_kit::link::client::LinkState;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::panel::{Beside, Panel, PartId};
use ahjo_app_kit::popup::OpensPopup;
use ahjo_app_kit::settings;
use ahjo_app_kit::theme::{Theme, size, theme};
use ahjo_app_kit::widgets::{kit, pane};
use gpui::{
    AnyElement, ClickEvent, Context, MouseButton, ScrollHandle, SharedString, Window, div,
    prelude::*, px,
};

/// A tab's words give way in the middle past this many letters.
const LABEL: usize = 24;

/// One part of the panel as the shell last drew it.
pub(crate) struct PartDrawn {
    /// The row of its tabs, and the tab it was last brought to with the
    /// panel's width then, and whether the row gave way to the list of
    /// those that do not fit.
    scroll: ScrollHandle,
    tab_was: Option<(String, f32, bool)>,
}

/// Where a tab is put: in a part, or in one of its own beside a part.
#[derive(Clone, Copy)]
enum Place {
    In(PartId),
    Beside(PartId, Beside),
}

/// A tab of the panel being dragged.
#[derive(Clone)]
struct DraggedTab {
    name: String,
    label: SharedString,
}

/// What follows the pointer meanwhile: its words.
impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        kit::panel(theme(cx))
            .px(px(size::HEAD_GAP))
            .child(pane::middle(&self.label, LABEL))
    }
}

impl Shell {
    /// The contents open in part `part` of the panel that stand on the page
    /// shown, in the order of their tabs.
    fn part_contents(&self, part: PartId, cx: &Context<Self>) -> Vec<Panel> {
        let page = self.shown_page().unwrap_or_default();
        let part = self.hub.read(cx).panel().part(part);
        part.map(|p| p.tabs_on(page).cloned().collect())
            .unwrap_or_default()
    }

    /// The row of part `part`'s tabs, brought to the one shown.
    pub(crate) fn panel_tabs(
        &mut self,
        part: PartId,
        shown: &Panel,
        width: f32,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let open = self.part_contents(part, cx);
        {
            let panels = &self.hub.read(cx).panels;
            self.panel_parts.retain(|id, _| panels.has_part(*id));
        }
        let drawn = self.panel_parts.entry(part).or_insert_with(|| PartDrawn {
            scroll: Default::default(),
            tab_was: None,
        });
        let scroll = drawn.scroll.clone();
        let at = open.iter().position(|p| p.name == shown.name);
        let past = tabs_out_of_sight(&scroll, open.len());
        // The tab shown is brought into sight when it or the row's width
        // changes, not held there: the row can be scrolled.
        let now = Some((shown.name.clone(), width, past > 0));
        if drawn.tab_was != now {
            drawn.tab_was = now;
            if let Some(at) = at {
                scroll.scroll_to_item(at);
                // That goes by the row as last drawn: once more when it is
                // drawn at its new width.
                let (me, scroll) = (cx.weak_entity(), scroll.clone());
                cx.defer(move |cx| {
                    scroll.scroll_to_item(at);
                    let _ = me.update(cx, |_, cx| cx.notify());
                });
            }
        }
        let mut row = pane::scroll_x("panel-tabs")
            .debug_selector(|| "panel-tabs".into())
            .flex_1()
            .items_stretch()
            .track_scroll(&scroll);
        for panel in &open {
            row = row.child(self.panel_tab(part, panel, panel.name == shown.name, t, cx));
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
                            self.host
                                .menu_from(me.clone(), move |s, _, cx| s.panel_list(part, cx)),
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
                            .menu_from(me.clone(), move |s, _, cx| s.panel_offers(Some(part), cx)),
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

    fn panel_tab(
        &self,
        part: PartId,
        panel: &Panel,
        active: bool,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let name = panel.name.clone();
        let label = panel.label(cx);
        let preview = self.hub.read(cx).panel().is_preview(&name);
        let group = SharedString::from(format!("panel-tab-{name}"));
        let selector = group.to_string();
        let dragged = DraggedTab {
            name: name.clone(),
            label: label.clone(),
        };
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
            .on_drag(dragged, |tab, _, _, cx| cx.new(|_| tab.clone()))
            .on_popup(
                MouseButton::Right,
                self.host.menu_from(cx.weak_entity(), move |s, _, cx| {
                    s.panel_tab_menu(part, &menu, cx)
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
        if let Some(content) = self.hub.read(cx).panel().get(name).cloned() {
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
        let Some(panel) = self.hub.read(cx).panel().get(name).cloned() else {
            return true;
        };
        // In another panel too, it stays open there: nothing is lost.
        let panels = &self.hub.read(cx).panels;
        let is_beside = panels.is_beside(panels.current().id(), name);
        let closes = is_beside || panel.may_close(window, cx);
        if closes {
            self.hub.update(cx, |h, cx| h.close_tab(name, cx));
            if !is_beside {
                panel.closed(cx);
            }
        } else {
            // What it asks is in its own content.
            self.hub.update(cx, |h, cx| h.select_panel(name, cx));
        }
        closes
    }

    fn panel_tab_menu(&mut self, part: PartId, name: &str, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let me = cx.weak_entity();
        let (one, rest) = (name.to_owned(), name.to_owned());
        let others: Vec<String> = (self.part_contents(part, cx).into_iter())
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
        if self.hub.read(cx).panel().shows(name, page) {
            rows[0] = rows[0].clone().chord("Ctrl+W");
        }
        if self.hub.read(cx).panel().is_preview(name) {
            let (me, name) = (me.clone(), name.to_owned());
            rows.push(MenuRow::new("Keep open", move |_, cx| {
                let _ = me.update(cx, |s, cx| {
                    s.hub.update(cx, |h, cx| h.keep_panel(&name, cx));
                });
            }));
        }
        for (beside, words) in [(Beside::Above, "Put above"), (Beside::Below, "Put below")] {
            let Some(place) = self.place_beside(part, name, beside, cx) else {
                continue;
            };
            let (me, name) = (me.clone(), name.to_owned());
            rows.push(MenuRow::new(words, move |window, cx| {
                let _ = me.update(cx, |s, cx| s.put_tab(&name, place, window, cx));
            }));
        }
        let panels = &self.hub.read(cx).panels;
        let current = panels.current().id();
        for panel in panels.all().iter().filter(|p| p.id() != current) {
            let (me, id, name) = (me.clone(), panel.id(), name.to_owned());
            let words = format!("Move to {}", panel.name());
            rows.push(MenuRow::new(words, move |_, cx| {
                let _ = me.update(cx, |s, cx| {
                    s.hub.update(cx, |h, cx| h.move_to_panel(&name, id, cx));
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

    /// Every tab of a part, the one shown checked.
    fn panel_list(&mut self, part: PartId, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let page = self.shown_page().unwrap_or_default();
        let open = self.part_contents(part, cx);
        open.into_iter()
            .map(|p| {
                let me = cx.weak_entity();
                let shows = self.hub.read(cx).panel().shows(&p.name, page);
                MenuRow::new(p.label(cx), move |window, cx| {
                    let _ = me.update(cx, |s, cx| s.show_panel_tab(&p.name, window, cx));
                })
                .checked(shows)
            })
            .collect()
    }

    /// Has the page of each tab that shows open its content again, where it
    /// was brought back after a restart and its node answers.
    pub(crate) fn reopen_shown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let hub = self.hub.read(cx);
        let page = self.shown_page().unwrap_or_default();
        let shown: Vec<_> = (hub.panel_on(page))
            .filter_map(|p| Some((p.name.clone(), p.page, p.waiting.clone()?)))
            .collect();
        for (name, page, view) in shown {
            let waiting = view.read(cx);
            if matches!(waiting.state, Waits::NoPage | Waits::Refused) {
                continue;
            }
            let tab = waiting.tab.clone();
            let hub = self.hub.read(cx);
            let live = hub.live_nodes();
            let is_live = match &tab.node {
                Some(node) => live.iter().any(|n| n.id.as_str() == node),
                None => hub.fleet.here().state == LinkState::Open,
            };
            let away = (!is_live).then(|| {
                let name = |node: &String| {
                    Some(settings::label(&hub.settings.nodes, node))
                        .filter(|name| !name.is_empty())
                        .unwrap_or_else(|| "its device".into())
                };
                tab.node.as_ref().map(name).unwrap_or_default()
            });
            let state = match (away, self.index_of(page)) {
                (Some(device), _) => Waits::Node(device),
                (None, Some(i)) => {
                    let part = hub.panel().holding(&name);
                    let has_keys = part.is_some() && hub.focused_part(window, cx) == part;
                    self.hub.update(cx, |h, _| h.reopens(&name));
                    self.pages[i].reopen(&tab.kept(), window, cx);
                    let is_open = self.hub.update(cx, |h, _| h.reopened());
                    let now = self.hub.read(cx).panel().get(&name);
                    // Its page may have shown what stands in no tab.
                    if is_open && now.is_none_or(|p| p.waiting.is_none()) {
                        let now = part.and_then(|part| {
                            let panel = self.hub.read(cx).panel();
                            panel.part(part)?.shown_on(self.shown_page()?).cloned()
                        });
                        if let Some(content) = now.filter(|_| has_keys) {
                            self.focus_panel(&content, window, cx);
                        }
                        continue;
                    }
                    Waits::Refused
                }
                (None, None) => Waits::NoPage,
            };
            view.update(cx, |waiting, cx| {
                if waiting.state != state {
                    waiting.state = state;
                    cx.notify();
                }
            });
        }
    }

    /// What can be opened in the panel, with its keys: from the plus of
    /// `part`, or in a panel that shows none. What is open already comes
    /// forward as it was left.
    pub(crate) fn panel_offers(
        &mut self,
        part: Option<PartId>,
        cx: &mut Context<Self>,
    ) -> Vec<MenuRow> {
        let chords = self.chords(cx);
        (chords.into_iter())
            .filter_map(|chord| {
                let (name, label) = chord.opens.clone()?;
                let me = cx.weak_entity();
                let id = chord.id.clone();
                let row = MenuRow::new(label, move |window, cx| {
                    let is_open = me.update(cx, |s, cx| {
                        let is_open = s.hub.read(cx).panel().get(&name).is_some();
                        if is_open {
                            s.show_panel_tab(&name, window, cx);
                        } else if part.is_some() {
                            // In the part whose plus it is.
                            s.hub.update(cx, |h, _| {
                                h.act_in_panel(part);
                                h.act_in_panel(None);
                            });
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

    /// Where Put above and Put below take the tab of `name` in part `part`:
    /// into a part of its own, or, alone in its part, into the next one.
    fn place_beside(
        &self,
        part: PartId,
        name: &str,
        beside: Beside,
        cx: &Context<Self>,
    ) -> Option<Place> {
        let panel = self.hub.read(cx).panel();
        let page = self.shown_page().unwrap_or_default();
        if panel.can_split(name, part, page) {
            let has_room = has_room(panel.count_split(name, page), self.panel_room);
            return has_room.then_some(Place::Beside(part, beside));
        }
        let ids: Vec<PartId> = panel.standing_on(page).map(|p| p.id()).collect();
        let at = ids.iter().position(|id| *id == part)?;
        let next = match beside {
            Beside::Above => at.checked_sub(1)?,
            Beside::Below => at + 1,
        };
        ids.get(next).map(|id| Place::In(*id))
    }

    /// Puts the tab of `name` at `place`, the keyboard in it.
    fn put_tab(&mut self, name: &str, place: Place, window: &mut Window, cx: &mut Context<Self>) {
        self.hub.update(cx, |h, cx| match place {
            Place::In(part) => h.move_panel(name, part, cx),
            Place::Beside(part, beside) => h.split_panel(name, part, beside, cx),
        });
        self.show_panel_tab(name, window, cx);
    }

    /// While a tab is dragged: where it can be let go on part `part`, each
    /// place outlined under the pointer. Its tab row takes it in; its upper
    /// and lower half make a part of its own there.
    pub(crate) fn drop_places(
        &self,
        part: PartId,
        height: f32,
        t: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if !cx.has_active_drag() {
            return Vec::new();
        }
        let half = (height - size::TAB_BAR) / 2.;
        let (page, room) = (self.shown_page().unwrap_or_default(), self.panel_room);
        let place = |to: Place, top: f32, height: f32, name: &'static str| {
            let hub = self.hub.downgrade();
            let takes = move |name: &str, cx: &gpui::App| {
                hub.upgrade().is_some_and(|hub| {
                    let panel = hub.read(cx).panel();
                    match to {
                        Place::In(part) => panel.holding(name).is_some_and(|p| p != part),
                        Place::Beside(part, _) => {
                            panel.can_split(name, part, page)
                                && has_room(panel.count_split(name, page), room)
                        }
                    }
                })
            };
            let shows = takes.clone();
            let accent = t.accent;
            div()
                .id((name, part))
                .debug_selector(move || format!("{name}-{part}"))
                .absolute()
                .left_0()
                .right_0()
                .top(px(top))
                .h(px(height))
                .drag_over::<DraggedTab>(move |d, tab, _, cx| match shows(&tab.name, cx) {
                    true => d.border_2().border_color(accent),
                    false => d,
                })
                .on_drop(cx.listener(move |s, tab: &DraggedTab, window, cx| {
                    cx.stop_propagation();
                    if takes(&tab.name, cx) {
                        s.put_tab(&tab.name, to, window, cx);
                    }
                }))
                .into_any_element()
        };
        let (above, below) = (Beside::Above, Beside::Below);
        vec![
            place(Place::In(part), 0., size::TAB_BAR, "panel-drop-in"),
            place(
                Place::Beside(part, above),
                size::TAB_BAR,
                half,
                "panel-drop-above",
            ),
            place(
                Place::Beside(part, below),
                size::TAB_BAR + half,
                half,
                "panel-drop-below",
            ),
        ]
    }
}

/// Whether `n` parts can stand in this much height.
fn has_room(n: usize, room: f32) -> bool {
    n as f32 * size::PART_MIN <= room
}

/// How many of the `n` tabs a row did not wholly show when it was last
/// drawn.
fn tabs_out_of_sight(scroll: &ScrollHandle, n: usize) -> usize {
    let row = scroll.bounds();
    // Where each tab lies before the row is scrolled.
    let scrolled = scroll.offset().x;
    (0..n)
        .filter_map(|i| scroll.bounds_for_item(i))
        .map(|tab| (tab.left() + scrolled, tab.right() + scrolled))
        .filter(|(left, right)| *left < row.left() - px(1.) || *right > row.right() + px(1.))
        .count()
}
