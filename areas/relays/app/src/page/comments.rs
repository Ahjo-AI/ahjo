//! Comments as the board shows them until it has its own look for them:
//! every reply on a step opens from a small mark on the step, as Figma's
//! comments do; the relay's own are in Activity.
use super::canvas::{CARD_SMALL, CARD_TEXT, View};
use super::*;
use ahjo_app_kit::theme::Theme;
use ahjo_relays_contract::{ON_RELAY, Relay, Reply, document::CommentsDocument};
use gpui::{AnyElement, FontWeight, Hsla, MouseButton, SharedString};

/// A card's comments opened beside it, with the field.
const OPEN_W: f32 = 320.;
const GAP: f32 = 6.;
/// The count on a card's comment mark.
const STICKY_SMALL: f32 = 10.5;
const PIN: f32 = 16.;
const PIN_MIN: f32 = 16.;

#[derive(Default)]
pub(super) struct CommentsUi {
    pub(super) open: Option<String>,
    /// The open comments are being written in Flow, not on the board: only
    /// one place holds the field.
    pub(super) in_flow: bool,
    loading: bool,
    error: Option<String>,
}
/// How much of its author's colour an open reply is tinted with: enough
/// to tell it from the page, never enough to read as a bar.
const TINT: f32 = 0.08;

/// A reply's look, an annotation rather than a banner: a rule at its left
/// in its author's colour (the agent's the accent, the user's amber),
/// a faint tint of it while its comment is open, and the plain page with a
/// grey rule once it is resolved.
struct Paper {
    rule: Hsla,
    fill: Hsla,
    text: Hsla,
}
fn paper(t: &Theme, agent: bool, done: bool) -> Paper {
    let own = if agent { t.accent } else { t.needs };
    if done {
        Paper {
            rule: t.divider,
            fill: own.opacity(0.),
            text: t.text2,
        }
    } else {
        Paper {
            rule: own,
            fill: own.opacity(TINT),
            text: t.text,
        }
    }
}
/// The small line over a reply: who, in their colour, and when.
fn byline(t: &Theme, reply: &Reply, done: bool) -> Div {
    let (agent, name) = author(&reply.author);
    div()
        .flex()
        .gap(px(GAP))
        .text_size(px(size::SMALL))
        .text_color(t.text2)
        .child(
            div()
                .font_weight(FontWeight::BOLD)
                .text_color(paper(t, agent, done).rule)
                .when(done, |d| d.text_color(t.text2))
                .child(name),
        )
        .child(when(reply))
}
/// Whether an agent wrote it, and the name its reply shows.
fn author(value: &str) -> (bool, String) {
    if ahjo_relays_contract::is_user(value) {
        return (false, "you".into());
    }
    let name = value.strip_prefix("agent:").unwrap_or(value);
    (true, if name.is_empty() { "agent" } else { name }.into())
}
fn when(reply: &Reply) -> String {
    let timestamp =
        crate::store::words::short_time(&reply.created_at, time::OffsetDateTime::now_utc());
    let timestamp = if reply.resolves {
        format!("{timestamp} · resolved it")
    } else {
        timestamp
    };
    if reply.edited_at.is_some() {
        format!("{timestamp} · edited")
    } else {
        timestamp
    }
}
/// Whether everything on `target` that asked for a change is resolved;
/// annotations alone leave it as it is.
fn resolved(comments: Option<&CommentsDocument>, target: &str) -> bool {
    comments.is_some_and(|comments| comments.resolved_on(target))
}
fn selector_of(target: &str) -> String {
    format!("canvas-comment-{target}")
}
/// Every reply on `target`, oldest comment first.
pub(super) fn card_replies(comments: &CommentsDocument, target: &str) -> Vec<Reply> {
    (comments.replies_on(target))
        .map(|(_, reply)| reply.clone())
        .collect()
}
/// What a reply is on.
fn reply_target(page: &RelaysPage, id: &str) -> String {
    (page.comments.as_ref())
        .and_then(|comments| comments.comment_of(id))
        .map(|comment| comment.on.clone())
        .unwrap_or_else(|| ON_RELAY.into())
}
impl RelaysPage {
    /// Comment: one word beside anything a comment can go on, opening a field
    /// right there.
    pub(super) fn comment_act(
        &self,
        t: &Theme,
        target: &str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selector = format!("flow-comment-{target}");
        let target = target.to_owned();
        pane::act(t, SharedString::from(selector.clone()), "Comment")
            .debug_selector(move || selector.clone())
            .tooltip(kit::tip("Comment here"))
            .on_click(cx.listener(move |page, _, window, cx| {
                page.open_comments(target.clone(), window, cx);
                page.comments_ui.in_flow = page.comments_ui.open.as_deref() == Some(&target);
            }))
            .into_any_element()
    }
    /// Whether the field for `target` is open here (in Flow or on the board).
    fn writing_in(&self, target: &str, flow: bool) -> bool {
        self.comments_ui.open.as_deref() == Some(target) && self.comments_ui.in_flow == flow
    }
    /// The replies on something as Flow shows them, under it: each as paper
    /// in its author's colour, and the field when a comment is being written
    /// here. None when there is nothing to show.
    pub(super) fn flow_comments(
        &self,
        t: &Theme,
        target: &str,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let replies = (self.comments.as_ref())
            .map(|n| card_replies(n, target))
            .unwrap_or_default();
        let open = self.writing_in(target, true);
        if replies.is_empty() && !open {
            return None;
        }
        let done = resolved(self.comments.as_ref(), target);
        let mut list = div()
            .debug_selector({
                let selector = format!("flow-comments-{target}");
                move || selector.clone()
            })
            .flex()
            .flex_col()
            .gap(px(GAP))
            .pt(px(GAP))
            .max_w(px(size::READING));
        for reply in &replies {
            let (agent, _) = author(&reply.author);
            let look = paper(t, agent, done);
            let mut head = div()
                .flex()
                .items_center()
                .gap(px(GAP))
                .child(byline(t, reply, done).flex_1());
            if ahjo_relays_contract::is_user(&reply.author) && !open {
                let (id, text) = (reply.id.clone(), reply.text.clone());
                let selector = format!("flow-reply-edit-{}", reply.id);
                head = head.child(
                    kit::button(t, SharedString::from(selector.clone()), "Edit", Kind::Quiet)
                        .debug_selector(move || selector.clone())
                        .on_click(cx.listener(move |page, _, window, cx| {
                            page.open_comments(reply_target(page, &id), window, cx);
                            page.select_reply(&id, &text, cx);
                            ahjo_app_kit::widgets::field::focus(&page.comment_draft, window, cx);
                        })),
                );
            }
            let row = div()
                .flex()
                .flex_col()
                .gap(px(EDGE))
                .px(px(size::ROW_PAD))
                .py(px(GAP))
                .border_l(px(EDGE))
                .border_color(look.rule)
                .bg(look.fill)
                .text_color(look.text)
                .child(head)
                .child(reply.text.clone());
            list = list.child(row);
        }
        if open {
            list = list.child(self.comment_draft_field(t, target, replies.is_empty(), cx));
        }
        Some(list.into_any_element())
    }
    /// The comments on the wires leaving `node`, each under a line saying
    /// which wire, for Flow to put under the step's "then" line.
    pub(super) fn flow_wire_comments(
        &self,
        t: &Theme,
        relay: &Relay,
        node: &str,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut out = Vec::new();
        let prefix = format!("{node}:");
        for wire in relay
            .wires
            .iter()
            .filter(|c| c.from.starts_with(&prefix) || c.from == node)
        {
            let Some(replies) = self.flow_comments(t, &wire.id, cx) else {
                continue;
            };
            let to = wire.to.split(':').next().unwrap_or_default();
            let route = wire.from.split_once(':').map_or("", |(_, port)| port);
            let on = match route {
                "pass" | "fail" => format!("On the {route} wire to {}", relay.card_name(to)),
                _ => format!("On the wire to {}", relay.card_name(to)),
            };
            out.push(
                div()
                    .pt(px(GAP))
                    .text_color(t.text2)
                    .child(on)
                    .into_any_element(),
            );
            out.push(replies);
        }
        out
    }
    /// The field a comment or reply is written in, with its Save and Discard.
    pub(super) fn comment_draft_field(
        &self,
        t: &Theme,
        target: &str,
        first: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let save = format!("flow-comment-save-{target}");
        let label = if self.comment_saving {
            "Saving…"
        } else if self.reply_id.is_some() {
            "Save edit"
        } else if first {
            "Add comment"
        } else {
            "Reply"
        };
        div()
            .flex()
            .flex_col()
            .gap(px(GAP))
            .child(
                div()
                    .debug_selector(|| "flow-comment-field".into())
                    .child(self.comment_draft.clone()),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(GAP))
                    // The keys are on the buttons' tips, so the row fits
                    // the narrowest panel.
                    .justify_end()
                    .child(
                        kit::button(t, "flow-comment-discard", "Discard", Kind::Quiet)
                            .tooltip(kit::tip("Esc"))
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.discard_comment_draft(cx);
                                page.close_comments(cx);
                            })),
                    )
                    .child(
                        kit::button(t, SharedString::from(save.clone()), label, Kind::Primary)
                            .debug_selector(move || save.clone())
                            .tooltip(kit::tip("Ctrl+Enter"))
                            .when(!self.comment_saving, |d| {
                                d.on_click(
                                    cx.listener(|page, _, _, cx| {
                                        page.send_comment_draft(false, cx)
                                    }),
                                )
                            }),
                    ),
            )
    }
    /// Keep a failed read of the comments visible and let the user retry it.
    pub(super) fn load_comments(&mut self, node: String, slug: String, cx: &mut Context<Self>) {
        if self.comments_ui.loading {
            return;
        }
        self.comments_ui.loading = true;
        self.comments_ui.error = None;
        let generation = self.generation;
        let asked = self.host.call(
            NodeId(node.clone()),
            ahjo_relays_contract::commands::RelayListComments {
                relay: slug.clone(),
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |page, cx| {
                if page.generation != generation
                    || page.state.selected.as_ref() != Some(&(node, slug))
                {
                    return;
                }
                page.comments_ui.loading = false;
                match result {
                    Ok(listed) => {
                        page.comments = Some(listed.comments);
                        page.comments_ui.error = None;
                    }
                    Err(error) => {
                        page.comments_ui.error = Some(format!("{}: {}", error.code, error.message))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
    pub(super) fn open_comments(
        &mut self,
        target: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let on = target.clone();
        if self.leaves_first_in(window, |p, window, cx| p.open_comments(on, window, cx)) {
            return;
        }
        if self.comment_saving
            || self.comment_draft.read(cx).text != self.comment_base
            || self.editor.is_some() && self.unsaved(cx).is_some()
        {
            self.state.error =
                Some("Save or discard the current draft before opening another comment.".into());
            cx.notify();
            return;
        }
        self.editor = None;
        self.reply_id = None;
        self.comment_base.clear();
        self.comment_draft
            .update(cx, |field, cx| field.set("", false, cx));
        self.comments_ui.open = Some(target);
        self.comments_ui.in_flow = false;
        self.comments_etag = self.comments.as_ref().map(|comments| comments.etag.clone());
        ahjo_app_kit::widgets::field::focus(&self.comment_draft, window, cx);
        self.state.error = None;
        cx.notify();
    }
    pub(super) fn close_comments(&mut self, cx: &mut Context<Self>) {
        if self.comment_saving || self.comment_draft.read(cx).text != self.comment_base {
            self.state.error =
                Some("Save or discard the current comment draft before closing it.".into());
        } else {
            self.comments_ui.open = None;
            self.comments_etag = None;
            self.reply_id = None;
            self.comment_base.clear();
            self.comment_draft
                .update(cx, |field, cx| field.set("", false, cx));
            self.state.error = None;
        }
        cx.notify();
    }
    pub(super) fn canvas_comments(
        &self,
        t: &Theme,
        relay: &Relay,
        board: &board::Board,
        view: &View,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let Some(comments) = self.comments.as_ref() else {
            let notice = if let Some(error) = &self.comments_ui.error {
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .debug_selector(|| "canvas-comments-error".into())
                            .text_color(t.error)
                            .child(ahjo_app_kit::widgets::select::label(
                                "comments-error",
                                format!("Reading comments failed: {error}"),
                            )),
                    )
                    .child(
                        kit::button(t, "canvas-comments-retry", "Try again", Kind::Quiet)
                            .debug_selector(|| "canvas-comments-retry".into())
                            .on_click(cx.listener(|page, _, _, cx| {
                                if let Some((node, slug)) = page.state.selected.clone() {
                                    page.load_comments(node, slug, cx);
                                }
                            })),
                    )
            } else {
                div().text_color(t.dim).child("Reading comments…")
            };
            return vec![
                div()
                    .absolute()
                    .left(px(PAD))
                    .bottom(px(PAD))
                    .child(notice)
                    .into_any_element(),
            ];
        };
        let mut out = Vec::new();
        // Comments opened lie over everything else on the board, other
        // cards' marks included, so it goes last.
        let mut opened = Vec::new();
        for card in &board.cards {
            let replies = card_replies(comments, &card.id);
            // A gate carries its mark on the gate's own corner.
            let corner = relay
                .gates
                .iter()
                .find(|g| g.id == card.id)
                .map(|g| board::gate_frame(&g.criterion).pin)
                .map_or((card.x + card.w, card.y), |pin| {
                    (card.x + pin.0, card.y + pin.1)
                });
            out.push(self.comment_pin(t, card, corner, &replies, view, cx));
            if self.writing_in(&card.id, false) {
                opened.push(self.canvas_sticky(
                    t,
                    &card.id,
                    relay.card_name(&card.id),
                    &replies,
                    (card.x + card.w + GAP, card.y),
                    view,
                    cx,
                ));
            }
        }
        // A comment on a wire is read in Activity; it opens here only when
        // asked for.
        for wire in &board.wires {
            if self.writing_in(&wire.id, false) {
                let middle = wire.middle();
                let name = format!(
                    "{} → {}",
                    relay.card_name(&wire.from_card),
                    relay.card_name(&wire.to_card)
                );
                opened.push(self.canvas_sticky(
                    t,
                    &wire.id,
                    &name,
                    &card_replies(comments, &wire.id),
                    (middle.0, middle.1 + PIN),
                    view,
                    cx,
                ));
            }
        }
        out.extend(opened);
        out
    }
    /// A card's comment mark astride its top-right corner: how many replies
    /// its comments hold, or, under the pointer, a plus to begin one.
    fn comment_pin(
        &self,
        t: &Theme,
        card: &board::Card,
        corner: (f32, f32),
        replies: &[Reply],
        view: &View,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let z = view.zoom();
        let side = (PIN * z).max(PIN_MIN);
        let (right, top) = view.position(corner.0, corner.1);
        let has = !replies.is_empty();
        let done = resolved(self.comments.as_ref(), &card.id);
        let target = card.id.clone();
        let chosen = self.editor.as_ref().is_some_and(|ed| ed.id == card.id);
        let selector = format!("canvas-comment-pin-{target}");
        let tip = replies
            .last()
            .map(|n| format!("{}: {}", author(&n.author).1, n.text))
            .unwrap_or_else(|| "Add a comment".into());
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .absolute()
            .left(px(right - side / 2.))
            .top(px(top - side / 2.))
            .h(px(side))
            .min_w(px(side))
            .px(px(EDGE * z))
            .rounded(px(side / 2.))
            .border_1()
            .border_color(if has && !done { t.text2 } else { t.divider })
            .bg(t.raised)
            .text_size(px((STICKY_SMALL * z).max(size::SMALL - 2.)))
            .text_color(if done { t.dim } else { t.text })
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .opacity(if has || chosen { 1. } else { 0. })
            .hover(|d| d.opacity(1.))
            .tooltip(kit::tip(tip))
            .child(if has {
                replies.len().to_string()
            } else {
                "+".into()
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |page, _, window, cx| {
                page.open_comments(target.clone(), window, cx)
            }))
            .into_any_element()
    }
    #[allow(clippy::too_many_arguments)]
    fn canvas_sticky(
        &self,
        t: &Theme,
        target: &str,
        title: &str,
        replies: &[Reply],
        at: (f32, f32),
        view: &View,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let z = view.zoom();
        let (x, y) = view.position(at.0, at.1);
        let latest = replies.last();
        let done = resolved(self.comments.as_ref(), target);
        let look = paper(t, latest.is_some_and(|reply| author(&reply.author).0), done);
        let selector = selector_of(target);
        let base = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(OPEN_W * z))
            .p(px(GAP * z))
            .flex()
            .flex_col()
            .gap(px(GAP * z))
            // Opaque over the board, so no wire shows through its words.
            .border_1()
            .border_l(px(EDGE.max(EDGE * z)))
            .border_color(look.rule)
            .bg(t.raised)
            .text_color(look.text)
            .shadow_sm()
            .text_size(px(CARD_TEXT * z))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        let mut list = pane::scroll(SharedString::from(format!("canvas-comments-list-{target}")))
            .gap(px(GAP * z))
            .max_h(px(size::NOTICE * z));
        for reply in replies {
            let (_, name) = author(&reply.author);
            let edit_id = reply.id.clone();
            let delete_id = reply.id.clone();
            let edit_text = reply.text.clone();
            let delete_text = reply.text.clone();
            let row_selector = format!("canvas-reply-{}-{}", reply.id, name);
            let row_edge = paper(t, author(&reply.author).0, done).rule;
            let mut row = div()
                .debug_selector(move || row_selector.clone())
                .flex()
                .flex_col()
                .p(px(GAP * z))
                .border_l(px(EDGE.max(EDGE * z)))
                .border_color(row_edge)
                .child(byline(t, reply, done).text_size(px(CARD_SMALL * z)))
                .child(reply.text.clone());
            if ahjo_relays_contract::is_user(&reply.author) {
                let edit_selector = format!("canvas-reply-edit-{}", reply.id);
                let delete_selector = format!("canvas-reply-delete-{}", reply.id);
                row = row.child(div().flex()
                    .child(kit::button(t, SharedString::from(edit_selector.clone()), "Edit", Kind::Quiet).debug_selector(move || edit_selector.clone()).on_click(cx.listener(move |page, _, window, cx| { page.select_reply(&edit_id, &edit_text, cx); if page.reply_id.as_deref() == Some(edit_id.as_str()) { ahjo_app_kit::widgets::field::focus(&page.comment_draft, window, cx); } })))
                    .child(kit::button(t, SharedString::from(delete_selector.clone()), "Delete", Kind::Quiet).debug_selector(move || delete_selector.clone()).on_click(cx.listener(move |page, _, _, cx| {
                        if page.comment_saving || page.comment_draft.read(cx).text != page.comment_base { page.state.error = Some("Save or discard the current comment draft before deleting a reply.".into()); cx.notify(); return; }
                        page.select_reply(&delete_id, &delete_text, cx);
                        page.send_comment_draft(true, cx);
                    }))));
            }
            list = list.child(row);
        }
        let close_selector = format!("canvas-comment-close-{target}");
        let save_selector = format!("canvas-comment-save-{target}");
        let placeholder = if self.reply_id.is_some() {
            "Save edit"
        } else if replies.is_empty() {
            "Add comment"
        } else {
            "Reply"
        };
        base.child(
            div()
                .flex()
                .items_center()
                .child(
                    div()
                        .flex_1()
                        .font_weight(FontWeight::BOLD)
                        .child(title.to_owned()),
                )
                .child(
                    kit::close(t, close_selector, None)
                        .on_click(cx.listener(|page, _, _, cx| page.close_comments(cx))),
                ),
        )
        .child(list)
        .child(
            div()
                .debug_selector(|| "canvas-comment-field".into())
                .child(self.comment_draft.clone()),
        )
        .child(
            div()
                .flex()
                .justify_end()
                .gap(px(GAP * z))
                .when(
                    self.reply_id.is_some()
                        || self.comment_draft.read(cx).text != self.comment_base,
                    |d| {
                        d.child(
                            kit::button(t, "canvas-comment-discard", "Discard", Kind::Quiet)
                                .debug_selector(|| "canvas-comment-discard".into())
                                .on_click(
                                    cx.listener(|page, _, _, cx| page.discard_comment_draft(cx)),
                                ),
                        )
                    },
                )
                .child(
                    kit::button(
                        t,
                        SharedString::from(save_selector.clone()),
                        if self.comment_saving {
                            "Saving…"
                        } else {
                            placeholder
                        },
                        Kind::Primary,
                    )
                    .debug_selector(move || save_selector.clone())
                    .when(!self.comment_saving, |d| {
                        d.on_click(cx.listener(|page, _, _, cx| page.send_comment_draft(false, cx)))
                    }),
                ),
        )
        .when_some(self.state.error.clone(), |d, error| {
            d.child(
                div()
                    .debug_selector(|| "canvas-comment-error".into())
                    .text_color(t.error)
                    .child(ahjo_app_kit::widgets::select::label("comment-error", error)),
            )
        })
        .into_any_element()
    }
}
