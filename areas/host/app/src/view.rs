//! The Machine page's list: each node's machine, with its verdict and its
//! figures now in a line.

use crate::host_store::{self as store, Figure, percent};
use crate::page::HostPage;
use crate::tokens;
use ahjo_app_kit::{
    host::Node,
    theme::{self, Theme, size},
    widgets::{kit, pane},
};
use gpui::{AnyElement, Context, Div, KeyDownEvent, SharedString, Window, div, prelude::*, px};

impl Render for HostPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::theme(cx).clone();
        let nodes = self.host.nodes(cx);
        let chosen = self.chosen(cx);
        let several = nodes.len() > 1;
        let (mut rows, mut chosen_at) = (Vec::new(), None);
        for node in &nodes {
            self.node_rows(
                &t,
                node,
                several,
                chosen.as_ref(),
                &mut rows,
                &mut chosen_at,
                cx,
            );
        }
        // The row the keys reached stays in view.
        if std::mem::take(&mut self.reveal)
            && let Some(at) = chosen_at
        {
            self.list_scroll.scroll_to_item(at);
        }
        let rows = pane::scroll("host-list")
            .flex_1()
            .track_scroll(&self.list_scroll)
            .children(rows);
        let head = pane::list_head(&t, None);
        let list = pane::list_wide_frame(&t, head, rows);
        let node = chosen
            .as_ref()
            .and_then(|c| nodes.iter().find(|n| n.id.as_str() == c));
        let detail = match node {
            Some(node) => self.machine(&t, node, cx),
            // No node answers, in the words the other pages use.
            None => pane::detail(
                &t,
                "host-detail",
                pane::head(&t),
                pane::vacant(&t, "Not connected to the node.", None),
            ),
        };
        div()
            .id("host")
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, _, cx| s.key(e, cx)))
            .child(pane::page(&t, list, detail).text_color(t.text))
    }
}

impl HostPage {
    /// One node's rows join `out`, each a child of the list so the keys
    /// can scroll to it; `chosen_at` is where the chosen row stands.
    #[allow(clippy::too_many_arguments)]
    fn node_rows(
        &self,
        t: &Theme,
        node: &Node,
        several: bool,
        chosen: Option<&String>,
        out: &mut Vec<AnyElement>,
        chosen_at: &mut Option<usize>,
        cx: &mut Context<Self>,
    ) {
        let id = node.id.as_str();
        if several {
            out.push(
                div()
                    .flex_none()
                    .px(px(size::ROW_PAD))
                    .pt(px(size::LABEL_TOP))
                    .pb(px(size::LABEL_BOTTOM))
                    .child(kit::device_label(t, &node.device, &node.environment))
                    .into_any_element(),
            );
        }
        let on = chosen.is_some_and(|c| c == id);
        if on {
            *chosen_at = Some(out.len());
        }
        out.push(self.machine_row(t, node, on, cx));
    }

    /// The machine's row: its name and verdict, and every figure now.
    fn machine_row(&self, t: &Theme, node: &Node, on: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = node.id.as_str();
        let state = self.hosts.nodes.get(id).map(|n| &n.state);
        let (verdict, colour) = match state {
            _ if self.hosts.frame_errors(id).next().is_some() => {
                ("unreadable".to_string(), Some(t.error))
            }
            Some(s) if s.latest.is_some() => match self.trouble_count(s) {
                0 => ("all right".to_string(), None),
                n => (format!("{n} to look at"), Some(t.error)),
            },
            _ => ("waiting".to_string(), None),
        };
        let figures = state
            .and_then(|s| s.latest.as_ref())
            .map(|r| {
                store::bands(Some(r))
                    .into_iter()
                    .filter(|f| *f != Figure::Swap)
                    .map(|f| format!("{} {}", short(f), percent(f.now(r))))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        // Each figure whole or not at all: one that does not fit wraps onto
        // a line the row does not show.
        let figures = figures.into_iter().map(|f| div().flex_none().child(f));
        let selector = format!("host-row-{id}-machine");
        let verdict_selector = format!("host-verdict-{id}-{verdict}");
        let at = id.to_owned();
        pane::row(t, SharedString::from(selector.clone()), on)
            .debug_selector(move || selector)
            .h(px(tokens::MACHINE_ROW))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(size::HEAD_GAP))
                            .child(pane::cell(title(node)))
                            .child(
                                pane::meta(t, verdict, colour)
                                    .debug_selector(move || verdict_selector),
                            ),
                    )
                    .child(
                        second_line(t)
                            .h(px(tokens::FIGURES_H))
                            .flex_wrap()
                            .gap_x(px(size::HEAD_GAP))
                            .text_color(t.dim)
                            .children(figures),
                    ),
            )
            .on_click(cx.listener(move |page, _, window, cx| {
                window.focus(&page.focus, cx);
                page.choose(at.clone(), cx);
            }))
            .into_any_element()
    }
}

/// A two-line row's second line: small, one line.
fn second_line(_: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_size(px(size::SMALL))
}

/// A figure's name where a line has little room.
fn short(f: Figure) -> &'static str {
    match f {
        Figure::Cpu => "CPU",
        Figure::Memory => "mem",
        Figure::Swap => "swap",
        Figure::Gpu => "GPU",
        Figure::Vram => "VRAM",
        Figure::Disk(_) => "disk",
    }
}

pub fn title(node: &Node) -> String {
    if node.environment.is_empty() {
        node.device.clone()
    } else {
        format!("{} · {}", node.device, node.environment)
    }
}
