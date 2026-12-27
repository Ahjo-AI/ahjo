//! What the page draws on the app's tab bar, its tabs, and the surfaces
//! that open over it: Overview and the scrollback search. A tab's or a
//! session's name is edited where it is shown.

use super::chords::Action;
use super::page::{Act, Acts, Terminals};
use super::surface::{self, NameAt, Naming};
use crate::store::sessions::{self, Key};
use crate::store::workspace::{MAX_WINDOWS, Workspace, tab_label};
use crate::term::paint::{self, Look};
use crate::theme::{Theme, size, theme};
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::OpensPopup;
use ahjo_app_kit::widgets::kit;
use ahjo_app_kit::widgets::pane;
use ahjo_app_kit::widgets::pick::{Pick, Rows};
use gpui::{
    AnyElement, ContentMask, Context, Focusable, FontWeight, KeyDownEvent, MouseButton, Window,
    canvas, div, prelude::*, px,
};
use std::collections::HashMap;

impl Terminals {
    /// The Sessions tabs, in the page's place on the tab bar: a click shows
    /// one, a right click opens its menu, and renaming happens in the tab.
    pub fn render_tabs(
        &mut self,
        shown: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx).clone();
        // The tabs shrink and scroll when the bar is short of room, so the
        // other pages' tabs show, but not below one tab; `+` stays in reach
        // beside them.
        let mut bar = pane::scroll_x("terminal-tabs")
            .items_stretch()
            .track_scroll(&self.tab_scroll);
        // The active tab is brought into view whenever it, the number of
        // tabs or the window's width changes; the strip otherwise stays where
        // the user scrolled it.
        let (active, count) = (
            self.settings.workspace.active,
            self.settings.workspace.shown_tabs().len(),
        );
        let strip = self.tab_scroll.bounds();
        let width = f32::from(window.viewport_size().width).round() as i32;
        let key = (active, count, width);
        if self.tab_scrolled != Some(key) {
            self.bring_tab_into_view(active, window, cx);
            self.tab_scrolled = Some(key);
        }
        // Tabs scrolled out of the strip, on either side, as last painted.
        let offset = self
            .tab_scroll
            .offset()
            .x
            .clamp(-self.tab_scroll.max_offset().x, px(0.));
        let (mut before, mut after) = (Vec::new(), Vec::new());
        for i in 0..count {
            if let Some(tab) = self.tab_scroll.bounds_for_item(i) {
                if tab.left() + offset < strip.left() - px(1.) {
                    before.push(i);
                } else if tab.right() + offset > strip.right() + px(1.) {
                    after.push(i);
                }
            }
        }
        let ws = &self.settings.workspace;
        let renaming = match self.naming {
            Some(Naming::Tab(i)) => Some(i),
            _ => None,
        };
        for (i, tb) in ws.shown_tabs().iter().enumerate() {
            if renaming == Some(i) {
                bar = bar.child(
                    div()
                        .px(px(8.))
                        .w(px(size::TAB_FIELD))
                        .flex()
                        .items_center()
                        .child(self.name_edit.clone()),
                );
                continue;
            }
            let active = shown && ws.active == i;
            let offered = self.offered_in(i, cx);
            let marked = self.tab_marked(i) || !offered.is_empty();
            bar = bar.child(
                kit::tab(&t, ("terminal-tab", i), active, cx)
                    .debug_selector(|| format!("tab-sessions-{i}"))
                    .child(kit::tab_label(&tab_label(tb, i)))
                    .when(marked, |d| d.child(kit::waiting_dot(&t)))
                    .when(!offered.is_empty(), |d| {
                        let name = format!("offered-sessions-{i}");
                        let words = offered.join(", ");
                        d.child(div().debug_selector(move || name))
                            .tooltip(kit::tip(format!("A command asks to show {words}.")))
                    })
                    .on_click(
                        cx.listener(move |s, _, window, cx| s.run(Action::Tab(i), window, cx)),
                    )
                    .on_popup(
                        MouseButton::Right,
                        self.press_opens_menu(move |s, _| s.tab_menu(i)),
                    ),
            );
        }
        let more = |id: &'static str, hidden: &[usize], label: String| {
            let to = if id == "tabs-before" {
                hidden.last()
            } else {
                hidden.first()
            }
            .copied();
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_none()
                .px(px(6.))
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(size::SMALL))
                .text_color(t.accent)
                .hover(|d| d.text_color(t.text))
                .child(label)
                .on_click(cx.listener(move |s, _, window, cx| {
                    if let Some(i) = to {
                        s.bring_tab_into_view(i, window, cx);
                        cx.notify();
                    }
                }))
        };
        let mut bar = div()
            .flex()
            .items_stretch()
            .flex_shrink_1()
            .min_w(px(size::TAB_STRIP_LEAST))
            .when(!before.is_empty(), |d| {
                d.child(more("tabs-before", &before, format!("‹{}", before.len())))
            })
            .child(bar)
            .when(!after.is_empty(), |d| {
                d.child(more("tabs-after", &after, format!("{}›", after.len())))
            });
        if ws.shown_tabs().len() < crate::store::workspace::MAX_TABS {
            bar = bar.child(
                // Its id follows the count: the tab it adds lands where the
                // tooltip was, which goes with the element it belonged to.
                div()
                    .id(("tab-add", ws.shown_tabs().len()))
                    .flex_none()
                    .debug_selector(|| "tab-add".into())
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .text_color(t.dim)
                    .hover(|d| d.text_color(t.text))
                    .child("+")
                    .tooltip(kit::tip("New Sessions tab"))
                    .on_click(cx.listener(|s, _, window, cx| s.act(Act::NewTab, window, cx))),
            );
        }
        bar.child(self.render_views(cx)).into_any_element()
    }

    /// Scrolls tab `i` into the strip. The scroll lands as the strip is
    /// laid out, so the cues for hidden tabs are drawn again after it.
    fn bring_tab_into_view(&self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.tab_scroll.scroll_to_item(i);
        cx.on_next_frame(window, |_, _, cx| cx.notify());
    }

    /// Every Sessions tab's menu, CHROTE's: the tab, its layout and
    /// views, then what acts on its windows.
    pub fn tab_menu(&self, i: usize) -> Vec<MenuRow> {
        tab_menu(&self.acts(), &self.settings.workspace, i)
    }
}

/// Tab `i`'s menu, as CHROTE's tab menu reads.
pub(super) fn tab_menu(acts: &Acts, ws: &Workspace, i: usize) -> Vec<MenuRow> {
    let tab = &ws.tabs[i];
    let n = tab.count;
    let windows = (1..=MAX_WINDOWS)
        .map(|w| acts.row(w.to_string(), Act::Windows(i, w)).checked(n == w))
        .collect();
    let mut items = vec![
        acts.row("Rename tab", Act::RenameTab(i)),
        MenuRow::rule(),
        MenuRow::sub("Windows", Some(n.to_string()), windows),
    ];
    // Arranging and views act on the tab on screen.
    if i == ws.active {
        items.push(MenuRow::sub(
            "Arrange",
            None,
            super::views::arrange_rows(acts),
        ));
        items.push(MenuRow::sub(
            "Views",
            None,
            super::views::views_menu(acts, ws),
        ));
    }
    let bound = tab.shown().iter().any(|w| !w.is_empty());
    let clear = acts.row("Clear tab assignments", Act::ClearTab(i)).danger();
    items.extend([
        MenuRow::rule(),
        if bound {
            clear
        } else {
            clear.refused("No window here holds a session.")
        },
    ]);
    if ws.shown_tabs().len() > 1 {
        items.push(MenuRow::rule());
        items.push(acts.row("Close tab", Act::CloseTab(i)));
    }
    items
}

impl Terminals {
    /// Whether session `key`'s name is being edited `at` this place.
    pub(super) fn renaming_at(&self, key: &Key, at: NameAt) -> bool {
        let Some(Naming::Session(k, place, held)) = &self.naming else {
            return false;
        };
        // The list has the new name before or after the page hears that the
        // rename was done.
        let is_it = || {
            let listed = self.fleet.session(key);
            key.node == k.node && listed.is_some_and(|s| s.id == held.id)
        };
        *place == at && (k == key || is_it())
    }

    /// The field a session's name is edited in, where the name was. A
    /// press in it selects text instead of showing or dragging the row or
    /// tag it stands in.
    pub(super) fn name_field(&self) -> gpui::Stateful<gpui::Div> {
        div()
            .id("session-name-field")
            .debug_selector(|| "session-name-field".into())
            .flex_none()
            .w(px(size::TAB_FIELD))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(self.name_edit.clone())
    }

    /// Brings the rail's name field into view as it is first drawn, once
    /// [`Act::RenameAgain`] opened it there.
    pub(super) fn name_field_revealer(&self) -> impl IntoElement + use<> {
        let (reveal, scroll) = (self.reveal_name.clone(), self.rail_scroll.clone());
        gpui::canvas(
            move |bounds, window, cx| {
                if reveal.replace(false) {
                    ahjo_app_kit::widgets::pane::reveal(&scroll, bounds, cx);
                    window.refresh();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    pub(super) fn render_overview(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx).clone();
        // The cards fill the room they are given: as many columns as make
        // them largest at a terminal's shape, scrolling only when even the
        // smallest card would be too short to read.
        let room = self.overview_room.get();
        let room = if room.width > px(0.) {
            room
        } else {
            window.viewport_size()
        };
        // In the rail's order, which is the order the rest of the page uses.
        let mut list = self.fleet.all.clone();
        let rank: HashMap<Key, usize> = (self.rail_shown.iter().cloned())
            .enumerate()
            .map(|(i, k)| (k, i))
            .collect();
        list.sort_by_key(|s| rank.get(&Key::of(s)).copied().unwrap_or(usize::MAX));
        self.overview_order = list.iter().map(Key::of).collect();
        let grid_of = overview_grid(
            list.len(),
            f32::from(room.width) - 2. * OVERVIEW_PAD,
            f32::from(room.height) - 2. * OVERVIEW_PAD,
        );
        self.overview_columns.set(grid_of.columns);
        let measured = self.overview_room.clone();
        let entity = cx.entity().downgrade();
        let measure = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                if measured.get() != bounds.size {
                    measured.set(bounds.size);
                    // The first frame was laid out from the window's size.
                    let entity = entity.clone();
                    window.on_next_frame(move |_, cx| {
                        let _ = entity.update(cx, |_, cx| cx.notify());
                    });
                }
            },
        )
        .absolute()
        .inset_0();
        let mut grid = pane::scroll("overview-grid")
            .debug_selector(|| "overview-grid".into())
            .size_full()
            .track_scroll(&self.overview_scroll)
            .p(px(OVERVIEW_PAD))
            // Cards in wrapped lines, each line as tall as its cards, so
            // the lines below the window are measured and reached.
            .flex_row()
            .flex_wrap()
            .content_start()
            .gap(px(OVERVIEW_GAP))
            .child(div().absolute().w_0().h_0());
        self.overview_cursor = self.overview_cursor.min(list.len().saturating_sub(1));
        if list.is_empty() {
            grid = grid.child(kit::note(&t, "No sessions.", None));
        }
        let font = (self.settings.font_size - 1.).clamp(size::TERM_MIN.max(11.), 14.);
        // The cards are a pick list: the pointer's motion moves the card
        // Enter places, as the arrows do.
        let cards = Rows::new(
            "overview-cards",
            self.overview_order.get(self.overview_cursor).cloned(),
            cx,
            cx.listener(|sh, pick: &Pick<Key>, window, cx| match pick {
                Pick::Point(key) => {
                    let at = sh.overview_order.iter().position(|k| k == key);
                    if let Some(at) = at.filter(|at| *at != sh.overview_cursor) {
                        sh.overview_cursor = at;
                        cx.notify();
                    }
                }
                Pick::Take(key) => {
                    sh.close(surface::OVERVIEW, cx);
                    sh.place(key.clone(), window, cx);
                }
                Pick::Act(_) => {}
            }),
        );
        for (i, s) in list.iter().enumerate() {
            let key = Key::of(s);
            let pane = s.panes.first().map(|p| p.id);
            let screen = pane.and_then(|p| self.fleet.screen(&s.node, p));
            // Until its screen streams in, the card shows the node's text.
            let body = match screen {
                Some(screen) => {
                    let look = t.clone();
                    canvas(
                        |_, _, _| (),
                        move |bounds, _, window, cx| {
                            let s = screen.lock();
                            let m = paint::metrics(window, font);
                            let o = paint::origin(bounds, m, s.rows_to_show());
                            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                                paint::paint(
                                    &s,
                                    m,
                                    o,
                                    Look {
                                        theme: &look,
                                        cursor: false,
                                        focused: true,
                                        link: &[],
                                    },
                                    window,
                                    cx,
                                );
                            });
                        },
                    )
                    .size_full()
                    .into_any_element()
                }
                None => {
                    let text = pane
                        .and_then(|p| self.fleet.thumb(&s.node, p))
                        .map(|th| sessions::screen_tail(th, size::THUMB_LINES * 3))
                        .unwrap_or_default();
                    div()
                        .size_full()
                        .flex()
                        .flex_col()
                        .justify_end()
                        .overflow_hidden()
                        .text_size(px(font))
                        .text_color(t.term_fg)
                        .children(
                            text.lines()
                                .map(|l| div().whitespace_nowrap().child(l.to_string()))
                                .collect::<Vec<_>>(),
                        )
                        .into_any_element()
                }
            };
            let waiting = sessions::waiting(s);
            grid =
                grid.child(
                    cards
                        .row(key.clone())
                        .debug_selector(move || format!("overview-card-{i}"))
                        .w(px(grid_of.card.0))
                        .h(px(grid_of.card.1))
                        .flex()
                        .flex_col()
                        .bg(t.surface)
                        .border_1()
                        .border_color(if i == self.overview_cursor || waiting.is_some() {
                            t.accent
                        } else {
                            t.divider
                        })
                        .child(
                            div()
                                .h(px(26.))
                                .flex_none()
                                .px(px(8.))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .bg(t.raised)
                                .children(self.where_is(&s.node).map(|p| {
                                    super::node_mark::passport(&t, &p.device, &p.environment)
                                }))
                                .when(waiting.is_some(), |d| d.child(kit::waiting_dot(&t)))
                                .when(i == self.overview_cursor, |d| {
                                    d.child(div().text_color(t.accent).child("›"))
                                })
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .child(s.name.clone()),
                                )
                                .child(
                                    div()
                                        .text_size(px(size::TINY))
                                        .text_color(t.dim)
                                        .child(sessions::activity(s, super::page::now_ms())),
                                ),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_h_0()
                                .overflow_hidden()
                                .p(px(6.))
                                .bg(t.term_bg)
                                .child(
                                    div()
                                        .size_full()
                                        .child(body)
                                        .when(s.silent, |d| d.opacity(crate::theme::fade::DIMMED)),
                                ),
                        ),
                );
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::overview_key))
            .flex()
            .flex_col()
            .bg(t.bg)
            .child(
                div()
                    .h(px(size::STRIP))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(t.divider)
                    // The shell draws the close control at this bar's right.
                    .child(
                        div()
                            .flex_1()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("Overview · {} sessions", list.len())),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(measure)
                    .child(grid),
            )
            .into_any_element()
    }

    /// The shell handles Escape and chords before they reach this layer.
    fn overview_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let len = self.overview_order.len();
        if len == 0 {
            return;
        }
        let cursor = self.overview_cursor.min(len - 1);
        let columns = self.overview_columns.get();
        self.overview_cursor = match event.keystroke.key.as_str() {
            "left" => cursor.saturating_sub(1),
            "right" => (cursor + 1).min(len - 1),
            "up" => cursor.saturating_sub(columns),
            "down" => cursor.saturating_add(columns).min(len - 1),
            "enter" => {
                let key = self.overview_order[cursor].clone();
                self.close(surface::OVERVIEW, cx);
                self.place(key, window, cx);
                cx.stop_propagation();
                return;
            }
            _ => return,
        };
        // The first grid child is a marker that takes no room.
        self.overview_scroll
            .scroll_to_item(self.overview_cursor + 1);
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn render_find(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx).clone();
        let mut results = pane::scroll("find-results")
            .track_scroll(&self.find_scroll)
            .flex_1();
        let found = self.fleet.found();
        // Nothing searched yet says nothing: the field says what it does.
        let summary = found.as_ref().map(|(matches, done)| match *done {
            None => format!("Searching… {} found", matches.len()),
            Some((m, p, trunc)) => format!(
                "{m} {}, {p} {} searched{}",
                if m == 1 { "match" } else { "matches" },
                if p == 1 { "pane" } else { "panes" },
                if trunc { ", stopped early" } else { "" }
            ),
        });
        let query = self.find_query.read(cx).text.clone();
        let lead = hit_lead(self.host.panel_width(cx), &query);
        if let Some((matches, _)) = &found {
            let cursor = self.find_cursor.min(matches.len().saturating_sub(1));
            // Known by where they were found: matches stream in while a
            // click is pressed. The pointer's motion moves the match Enter
            // opens, as the arrows do.
            let at = |m: &crate::remote::Match| (m.node.clone(), m.pane, m.line);
            let order: Vec<(String, u32, u32)> = matches.iter().take(500).map(|m| at(m)).collect();
            let rows = Rows::new("find-results-rows", order.get(cursor).cloned(), cx, {
                let order = order.clone();
                cx.listener(
                    move |s, pick: &Pick<(String, u32, u32)>, window, cx| match pick {
                        Pick::Point(m) => {
                            let i = order.iter().position(|o| o == m);
                            if let Some(i) = i.filter(|i| *i != s.find_cursor) {
                                s.find_cursor = i;
                                cx.notify();
                            }
                        }
                        Pick::Take(m) => {
                            if let Some(i) = order.iter().position(|o| o == m) {
                                s.find_cursor = i;
                                s.open_match(i, window, cx);
                            }
                        }
                        Pick::Act(_) => {}
                    },
                )
            })
            .keeps(&self.find_query.read(cx).focus_handle(cx));
            for (i, m) in matches.iter().enumerate().take(500) {
                let name = match &m.of {
                    Some(of) => of.name.clone(),
                    None => format!("pane {}", m.pane),
                };
                let device = self.where_is(&m.node).map(|p| p.device).unwrap_or_default();
                results = results.child(
                    rows.row(at(m))
                        .debug_selector(move || format!("find-match-{i}"))
                        .px(px(12.))
                        .py(px(6.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .border_b_1()
                        .border_color(t.divider)
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(div().text_color(t.text).child(name))
                                .child(
                                    div()
                                        .text_size(px(size::SMALL))
                                        .text_color(t.dim)
                                        .child(device),
                                )
                                .child(
                                    div()
                                        .text_size(px(size::SMALL))
                                        .text_color(t.dim)
                                        .child(format!("line {}", m.line + 1)),
                                )
                                .children(m.ended.then(|| {
                                    div()
                                        .debug_selector(move || format!("find-ended-{i}"))
                                        .text_size(px(size::SMALL))
                                        .text_color(t.dim)
                                        .child("ended")
                                })),
                        )
                        .child(
                            div()
                                .text_size(px(size::SMALL))
                                .text_color(t.dim)
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(m.context[0].clone()),
                        )
                        .child(hit_line(&t, &m.context[1], &query, lead))
                        .child(
                            div()
                                .text_size(px(size::SMALL))
                                .text_color(t.dim)
                                .whitespace_nowrap()
                                .overflow_hidden()
                                .child(m.context[2].clone()),
                        ),
                );
            }
        }
        // It stands in the window's panel, beside the windows, which make
        // room for it: the hit opened stays in sight beside the list.
        div()
            .id("find")
            .debug_selector(|| "find-drawer".into())
            // Shift+Enter steps back; the field would take it as Enter.
            .capture_action(cx.listener(
                |s, _: &ahjo_app_kit::widgets::field::ShiftEnter, window, cx| {
                    s.step_match(false, window, cx);
                    cx.stop_propagation();
                },
            ))
            .size_full()
            .flex()
            .flex_col()
            .bg(t.surface)
            .child(
                div()
                    .p(px(12.))
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(self.find_query.clone())
                    .children(summary.map(|s| kit::note(&t, s, Some(t.dim)))),
            )
            .child(kit::rule(&t))
            .child(results)
            .into_any_element()
    }
}

/// A hit's line with the match in view and marked: the line from a little
/// before the match, which a long line would otherwise cut off.
fn hit_line(t: &Theme, line: &str, query: &str, lead: usize) -> gpui::Div {
    let row = div()
        .text_size(px(size::NOTE))
        .text_color(t.text)
        .whitespace_nowrap()
        .overflow_hidden();
    let Some((before, hit, after)) = crate::store::find::hit_parts(line, query, lead) else {
        return row.child(line.to_string());
    };
    row.flex()
        .child(div().flex_none().child(before))
        .child(
            div()
                .flex_none()
                .debug_selector(|| "find-hit".into())
                .bg(t.accent_light())
                .text_color(t.accent)
                .font_weight(FontWeight::SEMIBOLD)
                .child(hit),
        )
        .child(div().min_w_0().overflow_hidden().child(after))
}

/// Characters of a hit's line shown before the match in a drawer `width`
/// wide: as many as leave the match and a little after it in view, so a
/// line that fits is shown whole, as its context lines are.
fn hit_lead(width: f32, query: &str) -> usize {
    // A hit's line is mono at 12 px: a cell is about 0.6 of that wide.
    let room = ((width - 24.) / (12. * 0.6)).max(0.) as usize;
    room.saturating_sub(query.chars().count() + 8)
        .max(FIND_LEAD_LEAST)
}

/// Characters before the match that a narrow drawer still shows.
const FIND_LEAD_LEAST: usize = 24;

/// Overview's padding round its cards and the gap between them.
const OVERVIEW_PAD: f32 = 12.;
const OVERVIEW_GAP: f32 = 10.;
/// The shortest card that still shows a terminal's last lines.
const OVERVIEW_LEAST_H: f32 = 180.;
/// A card's best shape, width over height, near a terminal's.
const OVERVIEW_SHAPE: f32 = 1.6;

/// How Overview lays out `n` cards in `w` by `h`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct OverviewGrid {
    columns: usize,
    /// Each card's width and height.
    card: (f32, f32),
}

/// The columns that make `n` cards largest at a terminal's shape in `w`
/// by `h`; cards no shorter than [`OVERVIEW_LEAST_H`], the grid scrolling
/// past that.
fn overview_grid(n: usize, w: f32, h: f32) -> OverviewGrid {
    let w = w.max(OVERVIEW_LEAST_H);
    let h = h.max(OVERVIEW_LEAST_H);
    let mut best = OverviewGrid {
        columns: 1,
        card: (w, h),
    };
    let mut score = f32::MIN;
    for columns in 1..=n.max(1) {
        let rows = n.max(1).div_ceil(columns);
        let cw = (w - OVERVIEW_GAP * (columns - 1) as f32) / columns as f32;
        let ch = ((h - OVERVIEW_GAP * (rows - 1) as f32) / rows as f32).max(OVERVIEW_LEAST_H);
        // As large as the shape allows, either way it is short of, and
        // less for each card that has to be scrolled to.
        let tall = rows as f32 * ch + OVERVIEW_GAP * (rows - 1) as f32;
        let shown = cw.min(ch * OVERVIEW_SHAPE) * (h / tall).min(1.);
        if shown > score + 0.5 {
            score = shown;
            let ch = ch.min((cw / OVERVIEW_SHAPE * 1.25).max(OVERVIEW_LEAST_H));
            best = OverviewGrid {
                columns,
                card: (cw.floor(), ch.floor()),
            };
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overview_fills_the_window_and_scrolls_only_past_readable() {
        // Fourteen sessions at 1920x1080 less the chrome: every card shows,
        // in a grid that uses the width and the height.
        let g = overview_grid(14, 1880., 990.);
        let rows = 14usize.div_ceil(g.columns);
        assert!(g.columns >= 4 && g.columns <= 5, "{g:?}");
        assert!(g.card.0 > 340., "{g:?}");
        assert!(
            rows as f32 * (g.card.1 + OVERVIEW_GAP) <= 990. + OVERVIEW_GAP,
            "{g:?}"
        );
        // One session takes the room, at a terminal's shape.
        let one = overview_grid(1, 1880., 990.);
        assert_eq!(one.columns, 1);
        assert!(one.card.1 >= 900., "{one:?}");
        // Sixty do not shrink past reading: the grid scrolls.
        let many = overview_grid(60, 1880., 990.);
        assert_eq!(many.card.1, OVERVIEW_LEAST_H.floor());
    }

    fn key(name: &str) -> Key {
        Key {
            node: "n".into(),
            user: String::new(),
            name: name.into(),
        }
    }

    use super::super::page::Acts;
    use ahjo_app_kit::chords::Run;
    use std::{cell::RefCell, rc::Rc};

    /// The tab's menu, and which act each of its rows does.
    struct Menu {
        rows: Vec<MenuRow>,
        acts: Rc<RefCell<Vec<(Run, Act)>>>,
    }

    impl Menu {
        fn of(ws: &Workspace, i: usize) -> Self {
            let acts: Rc<RefCell<Vec<(Run, Act)>>> = Rc::default();
            let log = acts.clone();
            let bind = Acts::with(move |act| {
                let run: Run = Rc::new(|_, _| {});
                log.borrow_mut().push((run.clone(), act));
                run
            });
            Self {
                rows: tab_menu(&bind, ws, i),
                acts,
            }
        }

        /// The row reached through `labels`, each a row of the one before.
        fn row(&self, labels: &[&str]) -> Option<&MenuRow> {
            let mut rows = &self.rows;
            let mut found = None;
            for label in labels {
                let row = rows.iter().find(|r| r.label == *label)?;
                rows = &row.sub;
                found = Some(row);
            }
            found
        }

        /// What the row reached through `labels` does when picked.
        fn act(&self, labels: &[&str]) -> Option<Act> {
            let run = self.row(labels)?.run.clone()?;
            self.acts
                .borrow()
                .iter()
                .find(|(r, _)| Rc::ptr_eq(r, &run))
                .map(|(_, a)| a.clone())
        }
    }

    #[test]
    fn the_tab_menu_sets_the_window_count_and_marks_the_one_it_has() {
        let mut ws = Workspace::default();
        ws.set_windows(0, 3);
        let menu = Menu::of(&ws, 0);
        assert_eq!(menu.act(&["Windows", "2"]), Some(Act::Windows(0, 2)));
        let marked: Vec<_> = menu
            .row(&["Windows"])
            .unwrap()
            .sub
            .iter()
            .filter(|r| r.checked)
            .map(|r| r.label.clone())
            .collect();
        assert_eq!(marked, ["3"]);
    }

    #[test]
    fn views_are_kept_shown_and_deleted_from_the_tab_menu() {
        let mut ws = Workspace::default();
        let menu = Menu::of(&ws, 0);
        assert_eq!(
            menu.act(&["Views", "Keep this tab as view", "3  free"]),
            Some(Act::SaveView(3))
        );
        assert!(
            menu.row(&["Views", "Delete view"]).is_none(),
            "nothing to delete yet"
        );
        ws.save_view(3, Some("Morning"));
        let menu = Menu::of(&ws, 0);
        assert_eq!(menu.act(&["Views", "3  Morning"]), Some(Act::RecallView(3)));
        let delete = menu.row(&["Views", "Delete view", "3  Morning"]).unwrap();
        assert!(delete.danger, "deleting asks twice");
        assert_eq!(
            menu.act(&["Arrange", "Side by side"]),
            Some(Act::Arrange(crate::store::workspace::Arrange::Row))
        );
        // A tab not on screen is not arranged from its menu.
        ws.add_tab();
        assert!(Menu::of(&ws, 0).row(&["Arrange"]).is_none());
    }

    #[test]
    fn clear_says_why_it_is_refused() {
        let mut ws = Workspace::default();
        ws.add_tab();
        ws.show_tab(0);
        let clear = |ws: &Workspace| {
            Menu::of(ws, 0)
                .row(&["Clear tab assignments"])
                .unwrap()
                .refused
        };
        assert!(clear(&ws));
        ws.bind(0, key("a"), None);
        assert!(!clear(&ws));
        assert_eq!(
            Menu::of(&ws, 1).act(&["Rename tab"]),
            Some(Act::RenameTab(1))
        );
    }

    #[test]
    fn the_last_tab_offers_no_close() {
        let mut ws = Workspace::default();
        assert!(Menu::of(&ws, 0).row(&["Close tab"]).is_none());
        ws.add_tab();
        assert_eq!(Menu::of(&ws, 1).act(&["Close tab"]), Some(Act::CloseTab(1)));
    }
}
