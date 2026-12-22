//! The Machine page: the chosen node's machine across the whole page, so
//! its load has the width. With one node there is nothing to choose; with
//! several, each is an option in the machine's head, marked by how much
//! on it needs looking at.

use crate::page::HostPage;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::OpensPopup;
use ahjo_app_kit::{
    host::Node,
    theme::{self, Theme, size},
    widgets::{kit, pane},
};
use gpui::{Context, Div, KeyDownEvent, MouseButton, Window, div, prelude::*, px};

impl Render for HostPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme::theme(cx).clone();
        let nodes = self.host.nodes(cx);
        let chosen = self.chosen(cx);
        let node = chosen
            .as_ref()
            .and_then(|c| nodes.iter().find(|n| n.id.as_str() == c));
        let switcher = self.switcher(&t, &nodes, chosen.as_deref(), cx);
        let detail = match node {
            Some(node) => {
                let content = f32::from(window.viewport_size().width)
                    - self.host.side_room(cx)
                    - size::PAD * 2.;
                self.machine(&t, node, switcher, content, cx)
            }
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
            .bg(t.bg)
            .text_color(t.text)
            .child(detail)
    }
}

impl HostPage {
    /// The nodes to choose among, as options on one line in the head, in
    /// place of its title: none with one node. An option names its node
    /// and how much on its machine needs looking at. The options with no
    /// room give way into the "…" menu beside them, as a head's acts do.
    fn switcher(
        &self,
        t: &Theme,
        nodes: &[Node],
        chosen: Option<&str>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        if nodes.len() < 2 {
            return None;
        }
        // The chosen node is the head's title; the others are options.
        let words: Vec<(String, String)> = nodes
            .iter()
            .filter(|node| Some(node.id.as_str()) != chosen)
            .map(|node| (node.id.to_string(), self.option_words(node)))
            .collect();
        let options = words
            .iter()
            .enumerate()
            .map(|(i, (id, words))| {
                let at = id.clone();
                let selector = format!("host-node-{words}");
                let option = kit::option(t, format!("host-node-{id}"), words.clone(), false)
                    .debug_selector(move || selector)
                    .whitespace_nowrap()
                    .on_click(cx.listener(move |page, _, window, cx| {
                        window.focus(&page.focus, cx);
                        page.choose(at.clone(), cx);
                    }));
                (i, option)
            })
            .collect();
        let fold = self.node_fold.clone();
        let more = pane::act(t, "host-nodes-more", "…")
            .debug_selector(|| "host-nodes-more".into())
            .tooltip(kit::tip("The other nodes"))
            .on_popup(
                MouseButton::Left,
                self.host
                    .menu_from(cx.entity().downgrade(), move |_, _, cx| {
                        let row = |i: usize| {
                            let (id, label) = words[i].clone();
                            let me = cx.entity().downgrade();
                            MenuRow::new(label, move |window, cx| {
                                let _ = me.update(cx, |page, cx| {
                                    window.focus(&page.focus, cx);
                                    page.choose(id.clone(), cx);
                                });
                            })
                        };
                        let folded = fold.menu(row, vec![]);
                        // Every node fits: the menu has them all.
                        if folded.is_empty() {
                            (0..words.len()).map(row).collect()
                        } else {
                            folded
                        }
                    }),
            );
        Some(
            div()
                .debug_selector(|| "host-nodes".into())
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(size::HEAD_GAP))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .child(pane::folding(&self.node_fold, options)),
                )
                .child(more),
        )
    }

    /// A node's option: its name, and how much needs looking at.
    fn option_words(&self, node: &Node) -> String {
        let id = node.id.as_str();
        let unreadable = self.hosts.frame_errors(id).next().is_some();
        let troubles = self
            .hosts
            .nodes
            .get(id)
            .map(|n| &n.state)
            .filter(|s| s.latest.is_some())
            .map(|s| self.trouble_count(s));
        option_words(node, unreadable, troubles)
    }
}

/// A node's option in the head: its name, then "unreadable" when its
/// readings do not read, or how many things on it want a look.
pub(crate) fn option_words(node: &Node, unreadable: bool, troubles: Option<usize>) -> String {
    let mut words = title(node);
    match (unreadable, troubles) {
        (true, _) => words.push_str(" · unreadable"),
        (false, Some(n)) if n > 0 => words.push_str(&format!(" · {n} to look at")),
        _ => {}
    }
    words
}

pub fn title(node: &Node) -> String {
    if node.environment.is_empty() {
        node.device.clone()
    } else {
        format!("{} · {}", node.device, node.environment)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_core::NodeId;

    fn node(device: &str, environment: &str) -> Node {
        Node {
            id: NodeId(format!("{device}-{environment}")),
            device: device.into(),
            environment: environment.into(),
        }
    }

    #[test]
    fn an_option_names_its_node_and_what_wants_a_look() {
        let rig = node("rig", "wsl");
        assert_eq!(option_words(&rig, false, None), "rig · wsl");
        assert_eq!(option_words(&rig, false, Some(0)), "rig · wsl");
        assert_eq!(
            option_words(&rig, false, Some(2)),
            "rig · wsl · 2 to look at"
        );
        assert_eq!(
            option_words(&rig, true, Some(2)),
            "rig · wsl · unreadable",
            "unreadable says it before any count"
        );
        assert_eq!(option_words(&node("lap", ""), false, None), "lap");
    }
}
