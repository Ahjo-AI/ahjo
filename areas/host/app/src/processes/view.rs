//! The page: a head with how many run and how many failed, then each
//! node's owner cards side by side in columns that end near one another,
//! a card with a failing process first. A card's rows say the state with a
//! mark and a word, the memory where it is known; what is set up but off
//! waits folded under the rest. A row's menu holds its actions.

use super::store::{self, Change, Grouped, NodeProcesses, Process, ProcessKind};
use super::{ProcessesPage, Row};
use crate::host_store::bytes;
use crate::tokens;
use ahjo_app_kit::{
    column::Column,
    menu::MenuRow,
    popup::OpensPopup,
    theme::{self, Theme, size},
    widgets::{
        kit::{self, GripEdge},
        pane,
    },
};
use ahjo_host_contract::ProcessState;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Div, KeyDownEvent, MouseButton, SharedString, Window,
    div, prelude::*, px,
};

impl Render for ProcessesPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::theme(cx).clone();
        let nodes = self.host.nodes(cx);
        let chosen = self.chosen(cx);
        let several = nodes.len() > 1;
        let content =
            f32::from(window.viewport_size().width) - self.host.side_room(cx) - size::PAD * 2.;
        // The events give way to one card of processes, down to their
        // narrowest; where both would be squeezed, they go below the
        // processes, the window's width.
        let below = content < tokens::CARD_MIN + tokens::EVENTS_MIN;
        let most = (content - tokens::CARD_MIN).max(tokens::EVENTS_MIN);
        let column = Column {
            name: "processes.events",
            first: tokens::EVENTS_W,
            range: (tokens::EVENTS_MIN, most),
            edge: GripEdge::Left,
        };
        let events_w = self.host.column_width(column, window, cx);
        let room = if below { content } else { content - events_w };
        let (mut running, mut failed) = (0, 0);
        let mut body = div().flex().flex_col().gap(px(size::SECTION_GAP));
        if nodes.is_empty() {
            body = body.child(pane::vacant(&t, "Not connected to the node.", None));
        }
        for node in &nodes {
            let id = node.id.as_str();
            let mut part = div().flex().flex_col().gap(px(size::LABEL_BOTTOM));
            if several {
                part = part.child(kit::node_label(&t, &node.name).debug_selector({
                    let selector = format!("processes-node:{}", node.name);
                    move || selector
                }));
            }
            let Some(n) = self.processes.nodes.get(id) else {
                body = body.child(part.child(pane::empty(&t, "Reading the processes…", None)));
                continue;
            };
            if let Some(error) = &n.error {
                part = part.child(
                    trouble(&t, format!("The processes could not be read: {error}"))
                        .debug_selector(|| "processes-unread".into()),
                );
            }
            for error in &n.errors {
                part = part.child(trouble(&t, error.clone()));
            }
            let Some(list) = &n.list else {
                if n.error.is_none() {
                    part = part.child(pane::empty(&t, "Reading the processes…", None));
                }
                body = body.child(part);
                continue;
            };
            running += list
                .iter()
                .filter(|p| p.state == ProcessState::Running)
                .count();
            failed += list.iter().filter(|p| store::failing(p)).count();
            if list.is_empty() {
                part = part.child(pane::empty(&t, "Nothing is set up to run here.", None));
            }
            let cards = store::cards(list)
                .into_iter()
                .map(|g| {
                    let open = self.unfolded.contains(&(id.to_owned(), g.card.key()));
                    let off = if open { g.off.len() } else { 0 };
                    let weight = (g.shown.len() + off) as f32 + 1.5 + f32::from(!g.off.is_empty());
                    (weight, self.card(&t, id, n, g, chosen.as_ref(), cx))
                })
                .collect();
            body = body.child(part.child(pane::columns(
                room,
                tokens::CARD_MIN,
                tokens::CARDS_MOST,
                cards,
            )));
        }
        let counts = format!("{running} running · {failed} failed");
        let head = pane::head(&t)
            .child(pane::title(&t, "Processes").flex_none())
            .child(
                div()
                    .debug_selector(move || format!("processes-counts-{counts}"))
                    .flex_1()
                    .child(pane::meta(
                        &t,
                        format!("{running} running · {failed} failed"),
                        (failed > 0).then_some(t.error),
                    )),
            )
            .child(
                pane::act(&t, "processes-refresh", "Refresh")
                    .debug_selector(|| "processes-refresh".into())
                    .tooltip(kit::tip("Read the processes again"))
                    .on_click(cx.listener(|s, _, _, cx| s.read_all(cx))),
            );
        let beside = (!below).then_some(column);
        let events = self.events_panel(&t, beside, ahjo_app_kit::hub::now_ms(), window, cx);
        div()
            .id("processes")
            .size_full()
            .flex()
            .when(below, |d| d.flex_col())
            .bg(t.bg)
            .text_color(t.text)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| s.key(e, cx)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .when(!below, |d| d.h_full())
                    .child(pane::detail_wide_scrolled(
                        &t,
                        "processes-scroll",
                        &self.scroll,
                        head,
                        body,
                    )),
            )
            .child(events)
    }
}

/// A line saying what could not be read, wrapping.
fn trouble(t: &Theme, text: String) -> Div {
    div()
        .min_w_0()
        .whitespace_normal()
        .text_size(px(size::SMALL))
        .text_color(t.error)
        .child(text)
}

impl ProcessesPage {
    /// One owner's card: its name, its rows, and what is off folded.
    fn card(
        &self,
        t: &Theme,
        node: &str,
        n: &NodeProcesses,
        g: Grouped,
        chosen: Option<&Row>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = g.card.key();
        let open = self.unfolded.contains(&(node.to_owned(), key.clone()));
        let selector = format!("processes-card-{}", g.card.title());
        let mut card = pane::tile(t, false)
            .debug_selector(move || selector)
            .pb(px(size::ROW_INSET))
            .child(pane::label(t, g.card.title()));
        let off = g.off.len();
        for p in g.shown.iter().chain(g.off.iter().filter(|_| open)) {
            let on = chosen.is_some_and(|(cn, cid)| cn == node && *cid == p.id);
            card = card.child(self.row(t, node, n, p, on, cx));
        }
        if off > 0 {
            let words = match open {
                false => format!("+ {off} set up but off"),
                true => format!("− hide the {off} set up but off"),
            };
            let fold = format!("processes-fold-{node}-{key}");
            let (at, card_key) = (node.to_owned(), key);
            card = card.child(
                pane::row(t, SharedString::from(fold.clone()), false)
                    .debug_selector(move || fold)
                    .child(pane::meta(t, words, None))
                    .on_click(cx.listener(move |page, _, _, cx| {
                        let k = (at.clone(), card_key.clone());
                        if !page.unfolded.remove(&k) {
                            page.unfolded.insert(k);
                        }
                        cx.notify();
                    })),
            );
        }
        card.into_any_element()
    }

    /// A process's row: its mark, its name, its memory where known and its
    /// state, or what an action on it says until it settles. Its menu holds
    /// what can be done to it.
    fn row(
        &self,
        t: &Theme,
        node: &str,
        n: &NodeProcesses,
        p: &Process,
        on: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let changing = n.changing.contains_key(&p.id);
        let state = match p.kind {
            // Recorded, not read: when it runs, as its definition says.
            ProcessKind::Windows if !p.triggers.is_empty() => p.triggers.join(", "),
            _ => n.shown(p).to_string(),
        };
        let colour = (store::failing(p) && !changing).then_some(t.error);
        let state_selector = format!("process-state-{node}-{}-{state}", p.id);
        let selector = format!("process-row-{node}-{}", p.id);
        let mut tip = vec![];
        if !p.description.is_empty() {
            tip.push(p.description.clone());
        }
        if let Some(starts) = &p.starts {
            tip.push(format!("Starts {starts}"));
        }
        if !p.triggers.is_empty() && p.kind != ProcessKind::Windows {
            tip.push(p.triggers.join(" · "));
        }
        if p.state == ProcessState::Recorded {
            tip.push("Recorded from the Windows side: its state is not read here.".into());
        }
        let (at, pid) = (node.to_owned(), p.id.clone());
        let mut line = pane::row(t, SharedString::from(selector.clone()), on)
            .debug_selector(move || selector)
            .child(glyph(t, p.state))
            .child(pane::cell(p.name.clone()).text_color(t.text))
            .when_some(p.memory, |row, m| row.child(pane::meta(t, bytes(m), None)))
            .child(
                div()
                    .debug_selector(move || state_selector)
                    .child(pane::meta(t, state, colour)),
            )
            .when(!tip.is_empty(), |row| row.tooltip(kit::tip(tip.join("\n"))))
            .on_popup(
                MouseButton::Left,
                self.host
                    .menu_from(cx.entity().downgrade(), move |page, _, cx| {
                        page.chosen = Some((at.clone(), pid.clone()));
                        cx.notify();
                        page.menu(&at, &pid, cx)
                    }),
            );
        if on {
            line = line.child(self.opener.track()).child(self.revealer(cx));
        }
        let said = n.failures.get(&p.id).or(n.unsettled.get(&p.id));
        match said {
            None => line.into_any_element(),
            Some(words) => div()
                .flex()
                .flex_col()
                .child(line)
                .child(
                    trouble(t, words.clone())
                        .debug_selector({
                            let said = format!("process-said-{node}-{}", p.id);
                            move || said
                        })
                        .px(px(size::ROW_PAD + tokens::SECOND_LINE_INDENT))
                        .pb(px(size::LABEL_BOTTOM))
                        .when(!n.failures.contains_key(&p.id), |d| d.text_color(t.dim)),
                )
                .into_any_element(),
        }
    }

    /// Brings the chosen row into view as it is drawn, once the keys or
    /// another page asked for it.
    fn revealer(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let page = cx.entity().downgrade();
        let scroll = self.scroll.clone();
        gpui::canvas(
            move |bounds, window, cx| {
                let (page, scroll) = (page.clone(), scroll.clone());
                window.defer(cx, move |_, cx| {
                    let asked = page
                        .update(cx, |p, _| std::mem::take(&mut p.reveal))
                        .unwrap_or(false);
                    if asked {
                        pane::reveal(&scroll, bounds, cx);
                    }
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// A process's menu: the actions its state offers, a stop asked
    /// before it runs, and why the rest are not offered.
    pub(crate) fn menu(&self, node: &str, id: &str, cx: &mut Context<Self>) -> Vec<MenuRow> {
        let Some(p) = self.processes.process(node, id) else {
            return vec![];
        };
        let me = cx.weak_entity();
        let mut rows: Vec<MenuRow> = store::actions(p)
            .into_iter()
            .map(|change| {
                let (me, at, id) = (me.clone(), node.to_owned(), id.to_owned());
                let row = MenuRow::new(change.label(p.kind), move |_, cx| {
                    let _ = me.update(cx, |page, cx| page.act(&at, &id, change, cx));
                })
                .key(change.verb());
                match change {
                    Change::Stop => row.danger(),
                    _ => row,
                }
            })
            .collect();
        if p.controllable && !p.stoppable() {
            let why = p.refusal.clone().unwrap_or_default();
            rows.push(MenuRow::new("Stop", |_, _| {}).refused(why));
        } else if let Some(why) = p.refusal.clone().filter(|_| !p.controllable) {
            rows.push(MenuRow::note(why));
        } else if rows.is_empty() && n_changing(self, node, id) {
            rows.push(MenuRow::note(format!("{} is changing", p.name)));
        }
        let copied = p.id.clone();
        rows.push(MenuRow::rule());
        rows.push(
            MenuRow::new("Copy id", move |_, cx: &mut App| {
                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))
            })
            .key("c"),
        );
        rows
    }
}

fn n_changing(page: &ProcessesPage, node: &str, id: &str) -> bool {
    page.processes
        .nodes
        .get(node)
        .is_some_and(|n| n.changing.contains_key(id))
        || page
            .processes
            .process(node, id)
            .is_some_and(|p| p.state.moving())
}

/// A state's mark: what works now filled, what starts half there, what
/// stops or is stopped an outline, a failure filled in the failed colour,
/// and what is not read here a dashed outline.
fn glyph(t: &Theme, state: ProcessState) -> Div {
    let dot = div()
        .size(px(tokens::GLYPH))
        .flex_none()
        .rounded_full()
        .overflow_hidden();
    match state {
        ProcessState::Running | ProcessState::Waiting | ProcessState::Watching => dot.bg(t.running),
        ProcessState::Starting => dot.bg(theme::alpha(t.running, tokens::FADED)),
        ProcessState::Failed => dot.bg(t.error),
        ProcessState::Stopping => dot.border_1().border_color(t.running),
        ProcessState::Unknown | ProcessState::Recorded => {
            dot.border_1().border_dashed().border_color(t.dim)
        }
        ProcessState::Stopped => dot.border_1().border_color(t.dim),
    }
}
