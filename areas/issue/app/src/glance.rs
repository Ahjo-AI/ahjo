//! An item in the Issue panel's tree opens its details in a card beside
//! its row (AH84 Q6 B): what it is, how it stands, who has it and what it
//! is part of, with what can be done to it. Its text, family and children
//! are read in the panel, through Open.

use crate::Issue;
use crate::store::issue::RowKey;
use crate::view::status_meta;
use crate::words;
use ahjo_app_kit::popup::{self, CardAct, OpensPopup, Popup, PopupId, Spot};
use ahjo_app_kit::theme::{size, theme};
use ahjo_app_kit::widgets::{kit, pane};
use gpui::{AnyElement, Context, MouseButton, Window, div, prelude::*, px};

/// The card's width: a glance, narrower than the panel.
const CARD_W: f32 = 340.;
/// How much of an item's text the card shows before Open.
const GIST: usize = 220;

/// The open card: its popup and the item it is about.
pub(crate) struct Glance {
    popup: PopupId,
    key: RowKey,
    opened: u64,
}

impl Issue {
    /// Opens `key`'s details beside `spot`, one card at a time.
    pub(crate) fn open_glance(
        &mut self,
        key: RowKey,
        spot: Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_glance(cx);
        self.glances += 1;
        let opened = self.glances;
        let view = popup::drawn(&cx.entity(), |w: &mut Self, _, cx| w.glance(cx), cx);
        let closed = cx.entity().downgrade();
        let popup = self.host.popup(
            Popup::beside(spot, view)
                .focus(self.glance_focus.clone())
                .on_dismiss(move |_, cx| {
                    let _ = closed.update(cx, |w, cx| {
                        if w.glance.as_ref().is_some_and(|g| g.opened == opened) {
                            w.glance = None;
                        }
                        cx.notify();
                    });
                }),
            cx,
        );
        self.glance = popup.map(|popup| Glance { popup, key, opened });
        window.focus(&self.glance_focus, cx);
        cx.notify();
    }

    /// Closes the card, if one is open.
    pub(crate) fn close_glance(&mut self, cx: &mut Context<Self>) {
        if let Some(g) = self.glance.take() {
            self.host.close_popup(g.popup, cx);
        }
    }

    /// The card's content. Once its item has left the board it closes
    /// rather than stand empty.
    fn glance(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let row = self
            .glance
            .as_ref()
            .and_then(|g| self.board.position(&g.key));
        let Some(row) = row else {
            let me = cx.entity().downgrade();
            cx.defer(move |cx| {
                let _ = me.update(cx, |w, cx| w.close_glance(cx));
            });
            return None;
        };
        // The snapshot leaves an item's text out; the card asks for it.
        self.want_text(row, cx);
        let t = theme(cx).clone();
        let r = &self.board.rows[row];
        let id = r.written_id(&self.board);
        let title = r.title.clone();
        let head = div()
            .flex()
            .items_start()
            .justify_between()
            .gap(px(size::HEAD_GAP))
            .child(
                div()
                    .debug_selector({
                        let s = format!("issue-glance-title-{title}");
                        move || s
                    })
                    .min_w_0()
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(title),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(status_meta(&t, r).map(|(_, c)| c).unwrap_or(t.text2))
                    .child(words::row_state(r).to_lowercase()),
            );
        let mut what = vec![id.clone()];
        if !r.kind.is_empty() {
            what.push(r.kind.clone());
        }
        if let Some(p) = r.priority {
            what.push(format!("{} priority", words::priority(p).0));
        }
        let parent = r.family.parent.as_ref().and_then(|p| {
            self.board
                .rows
                .iter()
                .find(|o| &o.reference == p || &o.id == p)
                .map(|o| o.title.clone())
        });
        let (text, unread) = match self.text_of(row) {
            crate::text::Text::Read(t) | crate::text::Text::Reading(Some(t)) => (t, None),
            crate::text::Text::Failed(why) => (String::new(), Some(why)),
            crate::text::Text::Reading(None) => (String::new(), None),
        };
        let gist = text.trim();
        let gist = (!gist.is_empty()).then(|| {
            let mut words: String = gist.chars().take(GIST).collect();
            if gist.chars().count() > GIST {
                words.push('…');
            }
            words
        });
        let body = div()
            .flex()
            .flex_col()
            .gap(px(size::HEAD_PAD))
            .child(div().text_color(t.text2).child(what.join(" · ")))
            .when(!r.assignees.is_empty(), |d| {
                d.child(pane::line(
                    &t,
                    "Who",
                    ahjo_app_kit::widgets::select::words(r.assignees.join(", ")),
                ))
            })
            .children(parent.map(|p| pane::line(&t, "Part of", p)))
            .when(!r.family.children.is_empty(), |d| {
                d.child(pane::line(
                    &t,
                    "Children",
                    r.family.children.len().to_string(),
                ))
            })
            .children(unread.map(|why| {
                div()
                    .debug_selector(|| "issue-glance-text-failed".into())
                    .text_color(t.error)
                    .child(ahjo_app_kit::widgets::select::label(
                        "text-failed",
                        format!("Its text did not read: {why}"),
                    ))
            }))
            .children(gist.map(|g| {
                div()
                    .debug_selector(|| "issue-glance-gist".into())
                    .text_color(t.text2)
                    .child(g)
            }));

        let me = self.me.clone();
        let key = self.glance.as_ref()?.key.clone();
        let open = key.clone();
        let mut acts = vec![
            CardAct::new("issue-glance-open", "Open", move |window, cx| {
                let _ = me.update(cx, |w, cx| {
                    w.close_glance(cx);
                    w.panel_item = Some(open.clone());
                    window.focus(&w.panel_focus, cx);
                    cx.notify();
                });
            })
            .key('o')
            .verb(),
        ];
        if self.board.projects[r.project].checkout.is_some() {
            let (me, key) = (self.me.clone(), key.clone());
            acts.push(
                CardAct::new("issue-glance-start", "Start a session", move |_, cx| {
                    let _ = me.update(cx, |w, cx| {
                        w.close_glance(cx);
                        w.start_session_on(&key, cx);
                    });
                })
                .key('s'),
            );
        }
        acts.push(
            CardAct::new("issue-glance-copy", "Copy id", move |_, cx| {
                ahjo_app_kit::widgets::select::copy(id.clone(), cx)
            })
            .key('c'),
        );
        let more_key = self.glance.as_ref()?.key.clone();
        let more = pane::act(&t, "issue-glance-more", "…")
            .debug_selector(|| "issue-glance-more".into())
            .tooltip(kit::tip(match r.url {
                Some(_) => "Copy its id and title, open it on GitHub",
                None => "Copy its id and title",
            }))
            .on_popup(
                MouseButton::Left,
                self.host
                    .menu_from(cx.entity().downgrade(), move |w, _, cx| {
                        w.item_menu(&more_key, cx)
                    }),
            )
            .into_any_element();
        Some(
            popup::card(
                &t,
                "issue-glance",
                &self.glance_focus,
                head,
                body,
                Some(more),
                acts,
            )
            .debug_selector(|| "issue-glance".into())
            .w(px(CARD_W))
            .text_color(t.text)
            .into_any_element(),
        )
    }
}
