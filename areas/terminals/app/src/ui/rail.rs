//! The Sessions rail and Peek. The rail lists every session the node
//! follows, by node, then by project; it is
//! this page's section of the side panel, so it shows on every page. On
//! any page a click peeks, Ctrl+ and Shift+click pick rows to kill
//! together, the menu does the rest; on this page a drag puts the session
//! in a window.
//! Peek is the session's terminal over the page shown, whichever it is,
//! used as in a window, without sizing it.

use super::page::{Act, PEEK_SLOT, Terminals};
use super::session_acts::Gesture;
use super::surface::NameAt;
use super::tiles::{DragPreview, Dragged};
use crate::store::devices;
use crate::store::sessions::{self, Key};
use crate::store::workspace::LinkState;
use crate::theme::{Theme, away, size, theme};
use ahjo_app_kit::drag::NodeFile;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::OpensPopup;
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::{field, fit, pane, pick};
use ahjo_terminals_contract::session_name;
use ahjo_terminals_contract::{AgentEvent, EventKind, Session};
use gpui::{
    AnyElement, Context, Entity, ExternalPaths, FontWeight, MouseButton, MouseDownEvent,
    Subscription, WeakEntity, Window, div, prelude::*, px,
};

/// The rail as the side panel holds it: the page draws it, and it draws
/// again whenever the page does.
pub struct Rail {
    page: WeakEntity<Terminals>,
    _page_changed: Subscription,
}

impl Rail {
    pub fn new(page: &Entity<Terminals>, cx: &mut Context<Self>) -> Self {
        Self {
            page: page.downgrade(),
            _page_changed: cx.observe(page, |_, _, cx| cx.notify()),
        }
    }
}

impl Render for Rail {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.page
            .update(cx, |p, cx| {
                p.know_nodes(cx);
                // Acting here is looking at the page, as inside it.
                div()
                    .size_full()
                    .capture_any_mouse_down(cx.listener(|s, _, _, _| s.acted = true))
                    .capture_key_down(cx.listener(|s, _, _, _| s.acted = true))
                    .child(if p.host.side_open(cx) {
                        p.render_rail(window, cx)
                    } else {
                        p.render_narrow_rail(cx)
                    })
                    .into_any_element()
            })
            .unwrap_or_else(|_| div().into_any_element())
    }
}

impl Terminals {
    pub fn render_rail(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx).clone();
        let tidy = self.render_tidy(cx);
        // The list's head as every page has it: the filter, then the acts.
        // Searching what sessions printed starts from the same words, as
        // the list's first row, so the head holds one search.
        let query = self.rail_search.read(cx).text.clone();
        // A filter that holds words shows how to empty it (Escape does too).
        let filter =
            div()
                .relative()
                .child(self.rail_search.clone())
                .when(!query.is_empty(), |d| {
                    d.child(
                        div()
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right(px(2.))
                            .flex()
                            .items_center()
                            .child(
                                kit::cross(&t, "rail-search-clear")
                                    .tooltip(kit::tip("Clear  Esc"))
                                    .on_click(cx.listener(|s, _, window, cx| {
                                        s.clear_rail_search(cx);
                                        field::focus(&s.rail_search, window, cx);
                                    })),
                            ),
                    )
                });
        let header = pane::list_head(&t, Some(filter.into_any_element()))
            .child(
                kit::button(&t, "rail-new", "New", Kind::Quiet)
                    .debug_selector(|| "rail-new".into())
                    .tooltip(kit::tip("Start a session"))
                    .on_click(cx.listener(|s, _, window, cx| {
                        s.run(super::chords::Action::Launcher, window, cx);
                    })),
            )
            .child(
                kit::button(&t, "rail-close", "‹", Kind::Quiet)
                    .debug_selector(|| "rail-close".into())
                    .tooltip(kit::tip(ahjo_app_kit::keys_file::with_hint(
                        "Hide sessions",
                        "sessions.panel",
                        cx,
                    )))
                    .on_click(cx.listener(|s, _, window, cx| {
                        s.run(super::chords::Action::Sessions, window, cx);
                    })),
            );
        // The filter matches names; the same words search what every
        // session printed, one click away.
        let search = (!query.trim().is_empty()).then(|| {
            let words = query.clone();
            pane::row(&t, "rail-search-inside", false)
                .debug_selector(|| "rail-search-inside".into())
                .child(pane::cell(format!("Search output for “{}”", query.trim())))
                // The key on the row itself: a tooltip lay over the words.
                .children(
                    ahjo_app_kit::keys_file::hint("sessions.find", cx)
                        .map(|keys| pane::meta(&t, keys, None)),
                )
                .on_click(cx.listener(move |s, _, window, cx| s.search_inside(&words, window, cx)))
        });
        let devices = self.rail_devices();
        let mut list = pane::scroll("rail-list")
            .flex_1()
            .track_scroll(&self.rail_scroll)
            .pb(px(8.));
        // Said while no node answers; one of several says so on its own line.
        let answers = (self.fleet.clients().iter()).any(|c| c.state == LinkState::Open);
        let here = self.fleet.here_id().and_then(|n| self.fleet.get(n));
        let note = match here.map(|c| c.state) {
            _ if answers => None,
            Some(LinkState::Open) => None,
            Some(LinkState::Lost | LinkState::Refused) => {
                Some("The node does not answer. Trying again by itself.".to_string())
            }
            Some(LinkState::Connecting) | None => Some("Connecting…".to_string()),
        };
        let quiet = |text: String| {
            div()
                .px(px(16.))
                .py(px(8.))
                .text_size(px(size::NOTE))
                .text_color(t.dim)
                .child(text)
        };
        // Once devices are listed, an away one says so in its own place and
        // the status line names it: nothing above them moves.
        if let Some(n) = note.filter(|_| devices.is_empty()) {
            list = list.child(quiet(n));
        }
        let mut shown = 0;
        // What a pick counts from: the rows as drawn, collapsed groups out.
        self.rail_shown.clear();
        let nodes = devices.iter().flat_map(|d| &d.nodes);
        let listed: Vec<_> = nodes.flat_map(|n| &n.sessions).collect();
        self.pick.follow(|key, held| {
            let node = key.split(':').next()?;
            let s = (listed.iter()).find(|s| s.node == node && held.is(s) != Some(false))?;
            Some(Key::of(s).text())
        });
        let nodes = devices.iter().flat_map(|d| &d.nodes);
        for (i, n) in nodes
            .filter(|n| devices::visible_in_search(n, &query))
            .enumerate()
        {
            let found = sessions::search(&n.sessions, &query);
            shown += found.len();
            // A search looks into a folded node too, and folds none.
            let searching = !query.trim().is_empty();
            let folded = !searching && self.node_folded(&n.node);
            let quiet = away(&t);
            let ink = if n.live { &t } else { &quiet };
            let mut block = div()
                .flex()
                .flex_col()
                .when(i > 0, |d| d.border_t_1().border_color(t.divider))
                .child(self.node_heading(ink, n, found.len(), folded, searching, cx));
            for group in sessions::groups(&found).iter().filter(|_| !folded) {
                if !self.collapsed(&group.fold_key(&n.node)) {
                    self.rail_shown
                        .extend(group.members.iter().map(|s| Key::of(s)));
                }
                block = block.child(self.group(ink, &n.node, group, n.live, cx));
            }
            list = list.child(block);
        }
        // A row chosen that is no longer drawn: the first is chosen again.
        if self
            .rail_at
            .as_ref()
            .is_some_and(|k| !self.rail_shown.contains(k))
        {
            self.rail_at = None;
            cx.notify();
        }
        if shown == 0 && here.is_some_and(|c| c.known) {
            list = list.child(quiet(if query.trim().is_empty() {
                "No sessions. New starts one.".to_string()
            } else {
                "No session matches.".to_string()
            }));
        }
        div()
            .track_focus(&self.rail_focus)
            .on_key_down(cx.listener(Self::rail_key))
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .children(search)
            .children(tidy)
            .child(list)
            .children(self.quota_foot(&t, cx))
            .into_any_element()
    }

    /// The devices the rail lists, each with its nodes and their sessions.
    pub(super) fn rail_devices(&self) -> Vec<devices::DeviceRows> {
        let fleet = &self.fleet;
        devices::devices(
            &self.nodes,
            &self.settings.kept,
            fleet.here_id(),
            |n| match fleet.get(n) {
                Some(c) => (
                    c.state == LinkState::Open,
                    c.known.then_some(&c.sessions[..]),
                ),
                None => (false, None),
            },
        )
    }

    /// Whether the session is on screen in the focused window.
    fn in_focused(&self, key: &Key) -> bool {
        let ws = &self.settings.workspace;
        ws.bound(key)
            .is_some_and(|(tab, w)| tab == ws.active && w == ws.focus)
    }

    /// What a session's row is marked with: what it asks, which outranks
    /// what it last reported (a question on its screen, else the
    /// needs-input report's), or else that report.
    pub(super) fn row_marks(&self, s: &Session) -> (Option<String>, Option<AgentEvent>) {
        let mark = self.marked(s).cloned();
        let asks = sessions::waiting(s).map(str::to_owned).or_else(|| {
            mark.as_ref()
                .filter(|e| e.kind == EventKind::NeedsInput)
                .map(|e| e.summary.clone())
        });
        let mark = mark.filter(|_| asks.is_none());
        (asks, mark)
    }

    /// The rail put away, in the column's narrow edge: each session as a
    /// square of its name's first letters, in the rail's order, folded or not, with what
    /// it asks or last reported at its corner; a click acts as on its row.
    pub fn render_narrow_rail(&mut self, cx: &mut Context<Self>) -> AnyElement {
        // The quota rows are not drawn here, so none says the pointer left.
        self.quota_tip = None;
        let t = theme(cx).clone();
        let mut list = pane::scroll("rail-narrow")
            .debug_selector(|| "rail-narrow".into())
            .flex_1()
            .py(px(4.));
        for d in self.rail_devices() {
            for n in d.nodes.iter().filter(|_| d.live) {
                let all: Vec<&Session> = n.sessions.iter().collect();
                for s in sessions::groups(&all).into_iter().flat_map(|g| g.members) {
                    let key = Key::of(s);
                    let in_focused = self.in_focused(&key);
                    let corner = match self.row_marks(s) {
                        (Some(_), _) => Some(ask_mark(&t, &key)),
                        _ if self.is_offered(s, cx) => Some(offered_dot(&t, &key)),
                        (None, Some(e)) => Some(event_dot(&t, &key, &e)),
                        (None, None) => None,
                    };
                    let initials: String = session_name::without_code(&s.name)
                        .chars()
                        .filter(|c| c.is_alphanumeric())
                        .take(2)
                        .collect();
                    let (name, k) = (s.name.clone(), key.clone());
                    list = list.child(
                        div()
                            .id(gpui::SharedString::from(format!("narrow-{}", key.text())))
                            .debug_selector({
                                let selector = format!("narrow-{}", key.text());
                                move || selector
                            })
                            .relative()
                            .mx_auto()
                            .my(px(2.))
                            .size(px(size::NARROW_ROW))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(size::RADIUS))
                            .cursor_pointer()
                            .text_size(px(size::SMALL))
                            .text_color(match (s.silent || !n.live, in_focused) {
                                (true, _) => t.dim,
                                (_, true) => t.text,
                                _ => t.text2,
                            })
                            .when(in_focused, |d| {
                                d.bg(t.raised).font_weight(FontWeight::SEMIBOLD)
                            })
                            .hover(|d| d.bg(t.accent_soft()))
                            .child(initials.to_uppercase())
                            .children(
                                corner
                                    .map(|c| div().absolute().top(px(-2.)).right(px(-2.)).child(c)),
                            )
                            .tooltip(kit::tip(name))
                            // The column opens only from its own edge.
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |sh, e: &gpui::ClickEvent, window, cx| {
                                sh.rail_click(&k, Gesture::of(&e.modifiers()), None, window, cx)
                            })),
                    );
                }
            }
        }
        list.into_any_element()
    }

    /// A node: its name and how many sessions it lists, which a click
    /// folds. It says "waiting" while it is away, or which of its tmux
    /// servers does not answer; folded, it still shows that a session asks.
    fn node_heading(
        &self,
        t: &Theme,
        n: &devices::NodeRows,
        count: usize,
        folded: bool,
        searching: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let silent = sessions::silent_servers(&n.sessions).filter(|_| n.live);
        let word = match silent {
            None if n.live => None,
            None => Some(waiting_word(t).into_any_element()),
            Some((short, whole)) => Some(no_answer_word(t, &n.node, short, whole)),
        };
        let asks = (n.sessions.iter())
            .filter(|_| folded)
            .find(|s| self.row_marks(s).0.is_some())
            .map(|s| ask_mark(t, &Key::of(s)));
        let key = sessions::node_fold_key(&n.node);
        let selector = format!("node-{}", n.node);
        div()
            .id(gpui::SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .h(px(size::NODE_ROW))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(6.))
            .when(!searching, |d| {
                d.cursor_pointer()
                    .hover(|d| d.bg(t.accent_soft()))
                    .on_click(cx.listener(move |s, _, _, cx| s.fold(&key, cx)))
            })
            .child(fold_glyph(t, folded))
            .child(
                div()
                    .id(gpui::SharedString::from(format!("node-name-{}", n.node)))
                    .debug_selector({
                        let selector = format!("rail-node:{}", n.label);
                        move || selector
                    })
                    .flex_1()
                    .min_w(px(size::NODE_NAME_MIN))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_weight(FontWeight::BOLD)
                    .text_color(t.text)
                    .child(n.label.clone())
                    .tooltip(kit::tip(n.label.clone())),
            )
            .children(word)
            .children(asks)
            .child(
                div()
                    .flex_none()
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    // Apart from "waiting", whose number it is not.
                    .ml(px(8.))
                    .child(count.to_string()),
            )
            .into_any_element()
    }

    /// Has the rail draw `key`'s row: open, its filter emptied and the
    /// row's group and node unfolded where they leave the row out.
    pub(super) fn show_row(&mut self, key: &Key, cx: &mut Context<Self>) {
        self.host.set_side_open(true, cx);
        if self.rail_shown.contains(key) {
            return;
        }
        self.clear_rail_search(cx);
        let folds: Vec<String> = (self.fleet.session(key).into_iter())
            .flat_map(|s| sessions::groups(&[s]))
            .map(|group| group.fold_key(&key.node))
            .chain([sessions::node_fold_key(&key.node)])
            .collect();
        (self.settings.collapsed_groups).retain(|fold| !folds.contains(fold));
        self.save(cx);
    }

    fn collapsed(&self, fold_key: &str) -> bool {
        let collapsed = &self.settings.collapsed_groups;
        collapsed.iter().any(|key| key == fold_key)
    }

    fn node_folded(&self, node: &str) -> bool {
        self.collapsed(&sessions::node_fold_key(node))
    }

    /// Folds the group or node of `fold_key`, or opens it again.
    fn fold(&mut self, fold_key: &str, cx: &mut Context<Self>) {
        let list = &mut self.settings.collapsed_groups;
        match list.iter().position(|key| key == fold_key) {
            Some(i) => drop(list.remove(i)),
            None => list.push(fold_key.to_owned()),
        }
        self.save(cx);
        cx.notify();
    }

    /// A project's sessions under its name, which a click folds.
    fn group(
        &self,
        t: &Theme,
        node: &str,
        group: &sessions::Group,
        live: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let g = group.fold_key(node);
        let collapsed = self.collapsed(&g);
        let selector = format!("group-{g}");
        let header = div()
            .id(gpui::SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .mx(px(size::ROW_INSET))
            .px(px(12. - size::ROW_INSET))
            .hover(|d| d.bg(t.accent_soft()))
            .pt(px(size::LABEL_TOP))
            .pb(px(size::LABEL_BOTTOM))
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .child(fold_glyph(t, collapsed))
            // Quieter than its node's name, which is in full colour.
            .child(kit::group_label(t, group.name.to_string()).flex_1())
            .child(kit::count(t, group.members.len()))
            .on_click(cx.listener(move |s, _, _, cx| s.fold(&g, cx)));
        let mut items = div().flex().flex_col();
        if !collapsed {
            for s in &group.members {
                items = items.child(self.row(t, s, live, cx));
            }
        }
        div()
            .mb(px(4.))
            .child(header)
            .child(items)
            .into_any_element()
    }

    fn row(&self, t: &Theme, s: &Session, live: bool, cx: &mut Context<Self>) -> AnyElement {
        let is_away = s.silent || !live;
        let quiet = away(t);
        let t = if is_away { &quiet } else { t };
        let key = Key::of(s);
        let shown = self.settings.workspace.bound(&key);
        let in_focused = self.in_focused(&key);
        let picked = self.pick.has(&key.text());
        // While the filter holds words, the row Enter would peek at.
        let filtering = !self.rail_search.read(cx).text.is_empty();
        let chosen = filtering
            && self
                .rail_at
                .as_ref()
                .map_or(self.rail_shown.first() == Some(&key), |k| *k == key);
        let (asks, mark) = self.row_marks(s);
        let is_offered = self.is_offered(s, cx);
        let activity = if live {
            sessions::activity(s, super::page::now_ms())
        } else {
            "waiting".to_string()
        };
        let (k1, k2, k3) = (key.clone(), key.clone(), key.clone());
        let name = s.name.clone();
        let found = sessions::found_in_name(s, &self.rail_search.read(cx).text);
        let id = gpui::SharedString::from(format!("row-{}", key.text()));
        let selector = id.to_string();
        let group = id.clone();
        let inset = size::ROW_INSET;
        let anchor = self.pick.anchor.as_deref() == Some(key.text().as_str());
        div()
            .id(id.clone())
            .group(group.clone())
            .debug_selector(move || selector)
            .when(anchor, |d| d.relative().child(self.pick_row.track()))
            .min_h(px(size::ROW))
            .mx(px(inset))
            // The names stand under their group's name.
            .pl(px(size::RAIL_ROW_LEAD - inset))
            .pr(px(4.))
            .flex()
            .items_center()
            .gap(px(6.))
            .cursor_pointer()
            .text_color(if shown.is_some() { t.text } else { t.text2 })
            .relative()
            .rounded(px(size::RADIUS))
            // The focused window's session on a quiet fill, its name in
            // weight; picked rows on the accent wash. No bars.
            .when(in_focused, |d| {
                d.bg(t.raised).font_weight(FontWeight::SEMIBOLD)
            })
            .when(picked, |d| d.bg(t.accent_light()))
            .when(chosen, |d| d.bg(t.accent_soft()))
            // While the search holds words the list is a pick list: the
            // pointer's motion moves the row Enter peeks at, as the arrows
            // do, and no other row tints. Otherwise the tint marks the
            // row under the pointer.
            .when(!filtering, |d| d.hover(|d| d.bg(t.accent_soft())))
            .when(filtering, |d| {
                let key = key.clone();
                d.on_mouse_move(cx.listener(move |sh, e: &gpui::MouseMoveEvent, _, cx| {
                    if pick::moved(e.position, cx) && sh.rail_at.as_ref() != Some(&key) {
                        sh.rail_at = Some(key.clone());
                        cx.notify();
                    }
                }))
            })
            // The news dot keeps its room on every row, so the names stand
            // in one column; what a session runs is said on the right.
            .child(
                div()
                    .flex_none()
                    .w(px(size::DOT_SLOT))
                    .flex()
                    .justify_center()
                    .map(|d| match (&asks, &mark) {
                        (Some(_), _) => d.child(ask_mark(t, &key)),
                        _ if is_offered => d.child(offered_dot(t, &key)),
                        (None, Some(e)) => d.child(event_dot(t, &key, e)),
                        (None, None) => d,
                    }),
            )
            .when_some(s.user.clone(), |d, u| d.child(kit::user_square(t, &u)))
            // What runs in it, before its name: the harness's mark, in a
            // slot every row keeps so the names stand in one column.
            .child(
                div()
                    .flex_none()
                    .w(px(size::HARNESS_SLOT))
                    .when(is_away, |d| d.opacity(crate::theme::fade::DIMMED))
                    .flex()
                    .justify_center()
                    .children(match sessions::running(s) {
                        sessions::Running::Harness(h) => crate::harness::harness_mark(h, 14., cx),
                        _ => None,
                    }),
            )
            // The name takes the room it needs, up to all of it; the
            // program's name beside it has what is left. The name is what a
            // person looks for.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_none()
                            .max_w_full()
                            .min_w_0()
                            .py(px(3.))
                            .flex()
                            .flex_col()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .child(if self.renaming_at(&key, NameAt::Rail) {
                                self.name_field()
                                    .relative()
                                    .child(self.name_field_revealer())
                                    .into_any_element()
                            } else {
                                name_label(&s.name, &found, t)
                                    .id(gpui::SharedString::from(format!("name-{}", key.text())))
                                    .tooltip(kit::tip(name.clone()))
                                    .into_any_element()
                            })
                            .children(asks.as_ref().map(|question| {
                                let question = question.lines().find(|l| !l.trim().is_empty());
                                div()
                                    .debug_selector(|| "row-asks".into())
                                    .text_size(px(size::SMALL))
                                    .text_color(t.needs)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(match question {
                                        Some(q) => format!("Asks: {}", q.trim()),
                                        None => "Asks for your answer".to_string(),
                                    })
                            }))
                            .children(mark.as_ref().filter(|e| !e.summary.is_empty()).map(|e| {
                                div()
                                    .text_size(px(size::SMALL))
                                    .text_color(t.dim)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(e.summary.clone())
                            })),
                    )
                    .children(command_word(t, s)),
            )
            .children(
                glyphs(s)
                    .into_iter()
                    .enumerate()
                    .map(|(n, (mark, why))| glyph(t, format!("{}-{n}", key.text()), mark, why)),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(px(size::TINY))
                    .text_color(if activity == "active" {
                        t.running
                    } else {
                        t.dim
                    })
                    .child(activity),
            )
            // The menu is always there at the row's end; a right click
            // opens it too.
            .child(
                div()
                    .id(gpui::SharedString::from(format!("rowmenu-{}", key.text())))
                    .debug_selector({
                        let selector = format!("rowmenu-{}", key.text());
                        move || selector
                    })
                    .flex_none()
                    .w(px(size::ROW_MENU))
                    .h(px(size::ROW_MENU))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(size::RADIUS_SMALL))
                    .text_color(t.dim)
                    .group_hover(group.clone(), |d| d.text_color(t.text2))
                    .hover(|d| d.bg(t.raised).text_color(t.text))
                    .child("…")
                    .on_popup(
                        MouseButton::Left,
                        self.press_opens_menu(move |sh, _| sh.menu_for(&k1)),
                    ),
            )
            .on_click(cx.listener(move |sh, e: &gpui::ClickEvent, window, cx| {
                let down = match e {
                    gpui::ClickEvent::Mouse(m) => Some(m.down.position),
                    _ => None,
                };
                sh.rail_click(&k2, Gesture::of(&e.modifiers()), down, window, cx)
            }))
            .on_popup(
                MouseButton::Right,
                self.press_opens_menu(move |sh, _| sh.menu_for(&k3)),
            )
            .on_drag(
                Dragged {
                    key: key.clone(),
                    from: None,
                },
                move |_, _, _, cx| cx.new(|_| DragPreview::named(name.clone())),
            )
            .into_any_element()
    }

    /// A picked row's menu is the pick's, as in CHROTE; any other row's
    /// is its own.
    fn menu_for(&self, key: &Key) -> Vec<MenuRow> {
        if self.pick.has(&key.text()) && !self.pick_targets().is_empty() {
            self.pick_menu()
        } else {
            self.row_menu(key)
        }
    }

    pub fn row_menu(&self, key: &Key) -> Vec<MenuRow> {
        self.session_rows(key, true)
    }

    /// A session's rows, with Peek or, in the peek itself, without.
    pub(super) fn session_rows(&self, key: &Key, peek: bool) -> Vec<MenuRow> {
        let acts = self.acts();
        // What shapes an agent in its folder: this one's, or, for a shell
        // or a program, one started there.
        let sees = if self.fleet.session(key).is_some_and(sessions::is_agent) {
            "What this agent sees"
        } else {
            "What an agent here sees"
        };
        let mut items = vec![];
        if peek {
            items.push(acts.row("Peek", self.peek_offer(key.clone()).1));
        }
        items.extend([
            acts.row(sees, Act::Sees(key.clone())),
            acts.row("Send to session…", Act::Send(key.clone())),
            acts.row("Schedule a prompt…", Act::Schedule(key.clone()))
                .key("d"),
            acts.row("Rename…", Act::Rename(key.clone(), NameAt::Rail)),
            self.copy_row(key),
            acts.row("Copy folder path", Act::CopyPath(key.clone())),
        ]);
        // Up to eight windows: one row, or a row per window behind one.
        let n = self.settings.workspace.windows().len();
        if n == 1 {
            items.push(acts.row("Attach to window", Act::Attach(key.clone(), 0)));
        } else {
            let to = (0..n)
                .map(|w| acts.row(format!("Window {}", w + 1), Act::Attach(key.clone(), w)))
                .collect();
            items.push(MenuRow::sub("Attach to window", None, to));
        }
        if self.settings.workspace.bound(key).is_some() {
            items.push(acts.row("Unassign", Act::Unassign(key.clone())));
        }
        items.push(MenuRow::rule());
        items.extend(self.kill_row(key));
        items
    }

    /// Peek: the session in a terminal over the page, used as in a window
    /// (typed into, pasted, scrolled back, selected, clicked) without
    /// sizing it. Escape is its program's; Shift+Escape, Close or a click
    /// anywhere outside its card closes it (the rail, the top bar, the
    /// page under it).
    pub fn render_peek(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        // Over another page only this draws, not the terminal page.
        self.see_in_front(window, cx);
        let t = theme(cx).clone();
        let p = self.peek.as_ref()?;
        let key = p.key.clone();
        let pane = p.pane;
        let session = self.fleet.session(&key).cloned();
        // A device that went keeps its last screen here, saying since when.
        let away = (!self
            .fleet
            .get(&key.node)
            .is_some_and(|c| c.state == LinkState::Open))
        .then(|| self.away_since(&key.node));
        let silent = session.as_ref().filter(|s| s.silent && away.is_none());
        let word = match &away {
            None if silent.is_some() => Some("no answer, last screen".to_string()),
            Some(Some(at)) => Some(format!("offline since {at}, last screen")),
            Some(None) => Some("offline, last screen".to_string()),
            None => self
                .histories
                .contains_key(&PEEK_SLOT)
                .then(|| "reading back".to_string()),
        };
        let device = self
            .node_called(&key.node)
            .unwrap_or_else(|| "the node".into());
        let (k2, k3, k4) = (key.clone(), key.clone(), key.clone());
        let header = div()
            .flex_none()
            .h(px(size::PEEK_HEAD))
            .px(px(12.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(t.divider)
            .children(self.node_name(&key.node, "peek", &t))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(key.name.clone()),
            )
            .children(word.map(|w| {
                div()
                    .flex_none()
                    .text_size(px(size::NOTE))
                    .text_color(t.dim)
                    .child(w)
            }))
            // Send to session opens the panel beside the page shown; a
            // window is the session menu's Attach to window (desk AH138).
            .child(
                kit::button(&t, "peek-send", "Send to session", Kind::Primary)
                    .debug_selector(|| "peek-send".into())
                    .on_click(cx.listener(move |s, _, window, cx| {
                        s.close(super::surface::PEEK, cx);
                        s.open_send(k2.clone(), window, cx);
                    })),
            )
            // Escape is the program's here, unlike every other layer, so
            // the way out says its key where it is seen.
            .child(
                div()
                    .flex_none()
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .child("Shift+Esc"),
            )
            .child(
                kit::close(&t, "peek-close", None)
                    .on_click(cx.listener(|s, _, _, cx| s.close(super::surface::PEEK, cx))),
            );
        let live = match (&session, pane) {
            (Some(s), Some(pane)) if away.is_none() && !s.silent => self.source(PEEK_SLOT, pane, s),
            _ => None,
        };
        let has_keys = self.peek.as_ref().is_some_and(|p| p.has_keys);
        let body: AnyElement = match (live, &session) {
            (Some(src), _) => self.term_body(PEEK_SLOT, src, has_keys, &t, cx),
            (None, None) => kit::note(&t, format!("{} is not running.", key.name), None)
                .p(px(16.))
                .into_any_element(),
            (None, Some(_)) => {
                let last = pane.and_then(|pane| self.fleet.screen(&key.node, pane));
                let note = kit::note(
                    &t,
                    match (away, silent) {
                        (Some(_), _) => format!("Waiting for {device}; it comes back by itself."),
                        (None, Some(s)) => format!(
                            "Waiting for {}; it comes back by itself.",
                            sessions::server_of(s)
                        ),
                        (None, None) => "Connecting…".to_string(),
                    },
                    None,
                )
                .into_any_element();
                self.detached_body(last, note, &t)
            }
        };
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .track_focus(&self.peek_focus)
                .when(self.slot_pane(super::page::PEEK_SLOT).is_some(), |d| {
                    d.key_context(ahjo_app_kit::widgets::TYPED_INTO)
                })
                .capture_any_mouse_down(cx.listener(|s, _, _, _| s.acted = true))
                .capture_key_down(cx.listener(|s, _, _, _| s.acted = true))
                .on_key_down(cx.listener(Self::term_key))
                .flex()
                .items_center()
                .justify_center()
                .bg(crate::theme::alpha(t.bg, 0.5))
                .child(Self::hears_the_pointer(
                    div()
                        .id("peek")
                        .debug_selector(|| "peek".into())
                        .w(gpui::relative(size::PEEK_SHARE))
                        .h(gpui::relative(size::PEEK_SHARE))
                        .flex()
                        .flex_col()
                        .bg(t.surface)
                        .border_1()
                        .border_color(if has_keys { t.accent } else { t.divider })
                        // A press anywhere in it takes the keyboard, which
                        // one that a command opened left where it was.
                        .capture_any_mouse_down(
                            cx.listener(|s, _, window, cx| s.give_peek_keys(window, cx)),
                        )
                        // Its terminal hears the pointer as a window's does;
                        // no press reaches the scrim, which would close it.
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Middle, |_, _, cx| cx.stop_propagation())
                        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                        // Files dropped on Peek go to its session through
                        // Send, as on a window.
                        .drag_over::<ExternalPaths>(|d, _, _, _| d.border_2())
                        .drag_over::<NodeFile>(|d, _, _, _| d.border_2())
                        .on_drop(cx.listener(move |s, paths: &ExternalPaths, window, cx| {
                            s.send_dropped(k3.clone(), paths.paths(), window, cx);
                        }))
                        .on_drop(cx.listener(move |s, file: &NodeFile, window, cx| {
                            s.send_dropped_node_file(k4.clone(), file, window, cx);
                        }))
                        // The scrim covers only the page; a down anywhere
                        // else in the window closes Peek as well.
                        .on_mouse_down_out(
                            cx.listener(|s, e: &MouseDownEvent, _, cx| s.peek_down_outside(e, cx)),
                        )
                        .child(header)
                        .child(
                            Self::body_hears_presses(
                                div()
                                    .debug_selector(|| "peek-body".into())
                                    .flex_1()
                                    .min_h_0()
                                    .flex()
                                    .flex_col(),
                                PEEK_SLOT,
                                cx,
                            )
                            .child(body),
                        ),
                    cx,
                ))
                .into_any_element(),
        )
    }
}

impl DragPreview {
    pub fn named(name: String) -> Self {
        DragPreview { name }
    }
}

/// The quiet word an away node carries.
fn waiting_word(t: &Theme) -> gpui::Div {
    div()
        .flex_none()
        .text_size(px(size::TINY))
        .text_color(t.dim)
        .child("waiting")
}

/// The arrow of a line that folds what is under it.
fn fold_glyph(t: &Theme, folded: bool) -> gpui::Div {
    div()
        .flex_none()
        .w(px(10.))
        .text_size(px(size::FOLD_GLYPH))
        .text_color(t.dim)
        .child(if folded { "▶" } else { "▼" })
}

/// Which server does not answer, in the place of [`waiting_word`]: cut to
/// the room there is, and in full under the pointer.
fn no_answer_word(t: &Theme, node: &str, short: String, whole: String) -> AnyElement {
    div()
        .id(gpui::SharedString::from(format!("no-answer-{node}")))
        .debug_selector(|| "rail-no-answer".into())
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(px(size::TINY))
        .text_color(t.dim)
        .child(short)
        .tooltip(kit::tip(whole))
        .into_any_element()
}

/// A program the session runs that is no harness, by its name at the row's
/// end; nothing for a shell or a harness, whose mark leads the row, or a
/// program named as the session is.
fn command_word(t: &Theme, s: &Session) -> Option<AnyElement> {
    match sessions::running(s) {
        sessions::Running::Command(c) if c != s.name => Some(
            div()
                // In the room the session's name leaves, at the row's end.
                .flex_1()
                .min_w_0()
                .flex()
                .justify_end()
                .child(
                    div()
                        .min_w_0()
                        .max_w(px(64.))
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(size::TINY))
                        .text_color(t.dim)
                        .child(c.to_string()),
                )
                .into_any_element(),
        ),
        _ => None,
    }
}

/// What the session runs, as CHROTE's row shows it: the harness mark, the
/// program's name, or nothing for a shell.
pub(super) fn running_mark(t: &Theme, s: &Session, cx: &gpui::App) -> Option<AnyElement> {
    match sessions::running(s) {
        sessions::Running::Harness(h) => crate::harness::harness_mark(h, 14., cx),
        sessions::Running::Command(c) => Some(
            div()
                .flex_none()
                .max_w(px(64.))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(size::TINY))
                .text_color(t.dim)
                .child(c.to_string())
                .into_any_element(),
        ),
        sessions::Running::Nothing => None,
    }
}

/// A session's name, fitted to its row's room (kit `fit::words`: first and
/// last words kept, the middle giving way only as far as it must), the
/// letters at `at` that the search found it by marked.
fn name_label(name: &str, at: &[usize], t: &Theme) -> gpui::Div {
    div()
        .min_w_0()
        .flex()
        .child(fit::words(name.to_string(), at.to_vec(), t.accent))
}

/// A window head's session name, fitted as the list's are.
pub(super) fn fitted_name(name: &str, t: &Theme) -> gpui::Div {
    name_label(name, &[], t)
}

/// The badges as CHROTE's row has them: one glyph each, windows and panes
/// sharing one.
fn glyphs(s: &Session) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = vec![];
    for b in sessions::badges(s) {
        match out.iter_mut().find(|(m, _)| *m == b.mark) {
            Some((_, why)) => {
                why.push(' ');
                why.push_str(&b.why);
            }
            None => out.push((b.mark, b.why)),
        }
    }
    out
}

/// A badge as one glyph, its explanation on hover.
/// An agent's report, while it is news: a dot in the colour of what it
/// said, done or waiting for the user.
fn event_dot(t: &Theme, key: &Key, e: &AgentEvent) -> AnyElement {
    let (why, colour) = match e.kind {
        EventKind::Finished => ("Its agent finished", t.done),
        EventKind::NeedsInput => ("Its agent needs input", t.needs),
    };
    div()
        .id(gpui::SharedString::from(format!("event-{}", key.text())))
        .flex_none()
        .child(kit::state_dot(colour))
        .tooltip(move |_, cx| cx.new(|_| kit::Tip(why.into())).into())
        .into_any_element()
}

/// A session a command asked to show while the user typed.
fn offered_dot(t: &Theme, key: &Key) -> AnyElement {
    let name = format!("offered-{}", key.text());
    div()
        .id(gpui::SharedString::from(name.clone()))
        .debug_selector(move || name)
        .flex_none()
        .child(kit::waiting_dot(t))
        .tooltip(kit::tip("A command asks to show it"))
        .into_any_element()
}

/// A session waiting for the user's answer: a question mark on the
/// colour of what waits for them, unlike a finished report's dot.
fn ask_mark(t: &Theme, key: &Key) -> AnyElement {
    div()
        .id(gpui::SharedString::from(format!("asks-{}", key.text())))
        .debug_selector({
            let selector = format!("asks-{}", key.text());
            move || selector
        })
        .flex_none()
        .size(px(size::ASK_MARK))
        .rounded_full()
        .bg(t.needs)
        .text_color(t.bg)
        .text_size(px(size::TINY))
        .font_weight(gpui::FontWeight::BOLD)
        .flex()
        .items_center()
        .justify_center()
        .child("?")
        .tooltip(|_, cx| {
            cx.new(|_| kit::Tip("It waits for your answer".into()))
                .into()
        })
        .into_any_element()
}

fn glyph(t: &Theme, id: String, mark: &'static str, why: String) -> AnyElement {
    div()
        .id(gpui::SharedString::from(format!("glyph-{id}")))
        .flex_none()
        .text_size(px(size::SMALL))
        .text_color(t.text2)
        .tooltip(move |_, cx| cx.new(|_| kit::Tip(why.clone().into())).into())
        .child(mark)
        .into_any_element()
}
