//! The answer panel: the agent's options as cards, his answer under them
//! in a card of its own, Send at its foot where the eye ends.
//!
//! What the agent says is written and what he did is drawn (AH14). The
//! agent's recommendation is its reason, in italics on the card it argues
//! for, signed with its name; his choice lifts its card: the accent's
//! border and a faint tint. Nothing is labelled: no radio, no tag, no
//! kicker, and no thin bar at an edge.

use crate::answer::{Said, Verdict};
use crate::app::DeskApp;
use crate::marks;
use crate::menus::Target;
use crate::model::{self, Ask, Choice, Form, Question};
use crate::tokens::{self, GAP_SMALL, META};
use crate::views::{button, check_block, chip, number};
use ahjo_app_kit::popup::OpensPopup;
use ahjo_app_kit::theme::{Theme, alpha, rgb, ty};
use ahjo_app_kit::widgets::grip::{self, Sizing};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::pane;
use ahjo_app_kit::widgets::select::Selectable;
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontStyle, FontWeight, HighlightStyle, MouseButton,
    SharedString, Stateful, Window, div, prelude::*, px, relative,
};
use std::cell::RefCell;

/// Between blocks of the conversation when copied, and between the lines
/// of one card.
pub const BLOCK: &str = "\n\n";
pub const LINE: &str = "\n";

/// Words of the conversation as `sel` keeps them: selected by the mouse,
/// copied, their web addresses links.
pub fn readable(
    sel: &RefCell<Selectable>,
    t: &Theme,
    words: impl Into<String>,
    sep: &'static str,
) -> AnyElement {
    readable_styled(sel, t, words, vec![], sep)
}

fn readable_styled(
    sel: &RefCell<Selectable>,
    t: &Theme,
    words: impl Into<String>,
    styles: Vec<(std::ops::Range<usize>, HighlightStyle)>,
    sep: &'static str,
) -> AnyElement {
    sel.borrow_mut()
        .linked(words, styles, sep, t.selection, t.accent)
}

/// Who asked, as the recommendation is signed: the agent's session,
/// which names it, before `asked_by`, which in an older ask may be the
/// machine's user and so read as if he had asked himself.
pub fn asker(ask: &Ask) -> String {
    named_asker(ask).unwrap_or("the agent").to_string()
}

/// The asker's name, when the ask gives one.
pub fn named_asker(ask: &Ask) -> Option<&str> {
    [&ask.session, &ask.asked_by]
        .into_iter()
        .map(|s| s.trim())
        .find(|s| !s.is_empty() && *s != ahjo_desk_contract::AN_AGENT)
}

/// Words to read, in the theme's reading face at its size.
fn reading(t: &Theme) -> Div {
    div()
        .font_family(t.ty.reading)
        .text_size(px(t.ty.read))
        .line_height(relative(ty::READ_LEADING))
}

/// A letter, a number or a question's title: the display face at the
/// reading size, at least bold, as a world sets its heads.
fn display(t: &Theme) -> Div {
    div()
        .font_family(t.ty.display)
        .font_weight(if t.ty.display_weight > FontWeight::BOLD {
            t.ty.display_weight
        } else {
            FontWeight::BOLD
        })
        .text_size(px(t.ty.read))
        .line_height(relative(ty::READ_LEADING))
}

/// The agent's reason for the option it recommends: italics in its voice,
/// signed (unless `by` is empty, when the sentence names the agent itself).
/// A recommendation that names no option stands alone the same way.
pub fn signed(sel: &RefCell<Selectable>, t: &Theme, reason: &str, by: &str) -> Div {
    let reason = reason.trim();
    let sign = if by.is_empty() {
        String::new()
    } else {
        format!(" — {by}")
    };
    let text = format!("{reason}{sign}");
    let cut = reason.len();
    let len = text.len();
    reading(t).text_color(t.text).child(readable_styled(
        sel,
        t,
        text,
        vec![
            (
                0..cut,
                HighlightStyle {
                    font_style: Some(FontStyle::Italic),
                    ..Default::default()
                },
            ),
            (
                cut..len,
                HighlightStyle {
                    color: Some(t.dim),
                    ..Default::default()
                },
            ),
        ],
        LINE,
    ))
}

/// An option as the agent made it: its letter hanging in the margin, its
/// name, why, and, on the one recommended, the agent's reason signed. The
/// one he chose (`on`) is lifted; one he can still choose (`live`) answers
/// the pointer.
#[allow(clippy::too_many_arguments)]
pub fn option_card(
    sel: &std::rc::Rc<RefCell<Selectable>>,
    t: &Theme,
    options: &[Choice],
    i: usize,
    o: &Choice,
    reason: Option<(String, String)>,
    on: bool,
    live: bool,
) -> Div {
    let letter = model::letter(options, i);
    let label = model::label(options, i);
    ahjo_app_kit::widgets::select::padded(sel, || {
        lifted(t, on)
            .flex()
            .px(px(tokens::CARD_PAD_X))
            .py(px(tokens::CARD_PAD_Y))
            .when(live && !on, |d| {
                d.hover(|d| d.border_color(alpha(t.accent, 0.6)))
            })
            .child(
                display(t)
                    .flex_none()
                    .w(px(tokens::HANG))
                    .text_color(if on { t.accent } else { t.dim })
                    .child(letter),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(tokens::CARD_LINES))
                    .child(
                        reading(t)
                            .text_color(t.text)
                            .font_weight(FontWeight::BOLD)
                            .child(readable(sel, t, label, BLOCK)),
                    )
                    .when(!o.why.trim().is_empty(), |d| {
                        d.child(reading(t).text_color(t.text2).child(readable(
                            sel,
                            t,
                            o.why.trim(),
                            LINE,
                        )))
                    })
                    .children(
                        reason.map(|(r, by)| signed(sel, t, &r, &by).mt(px(tokens::BEFORE_REASON))),
                    ),
            )
    })
}

/// A card, lifted when `on`: the accent's border and a faint tint. The
/// Desk marks what is chosen or in front this one way (AH14: never a thin
/// bar at an edge).
pub fn lifted(t: &Theme, on: bool) -> Div {
    div()
        .rounded(px(tokens::CARD_RADIUS))
        .border_1()
        .border_color(if on { t.accent } else { t.divider })
        .bg(if on { t.accent_light() } else { t.raised })
}

/// The reason a recommendation gives for `name`, when the card carries it.
/// A recommendation that gives no reason of its own (or only repeats the
/// option's why) still says whose it is.
pub fn card_reason(recommend: &str, name: &str, why: &str, by: &str) -> Option<(String, String)> {
    let r = crate::views::rest_of(recommend, name);
    if r.trim().is_empty() || r.trim() == why.trim() {
        return Some((format!("{by} would take this one."), String::new()));
    }
    Some((r, by.to_string()))
}

impl DeskApp {
    /// The conversation's `column` takes the mouse for its words: a drag
    /// selects them, a double press a word, a triple press a whole text;
    /// what is selected takes the keyboard from his words, so Ctrl+C
    /// copies it.
    pub fn selecting(&self, column: Div, cx: &mut Context<Self>) -> Div {
        ahjo_app_kit::widgets::select::track(column, &self.prose, cx.entity_id(), |_, _| {})
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|app, _, window, cx| {
                    if !app.prose.borrow().selection.is_empty() && !app.focus.is_focused(window) {
                        window.focus(&app.focus, cx);
                    }
                }),
            )
    }

    /// The options as cards, the recommended one with its reason; in the
    /// open round a click chooses one (again: no longer).
    pub fn option_cards(&mut self, t: &Theme, ask: &Ask, now: bool, cx: &mut Context<Self>) -> Div {
        let rec = ask.recommended();
        let by = asker(ask);
        let picked = if now { self.draft().pick } else { None };
        let answered: Vec<String> = ask
            .answer
            .as_ref()
            .map(|a| a.options.clone())
            .unwrap_or_default();
        let on_at =
            |i: usize, o: &Choice| picked == Some(i) || (!now && answered.contains(&o.name));
        let mut list = div().flex().flex_col().gap(px(tokens::CARD_GAP));
        for (i, o) in ask.options.iter().enumerate() {
            let on = on_at(i, o);
            let reason = (rec == Some(i))
                .then(|| card_reason(&ask.recommend, &o.name, &o.why, &by))
                .flatten();
            let sel = self.prose.clone();
            let card = option_card(&sel, t, &ask.options, i, o, reason, on, now).on_popup(
                MouseButton::Right,
                DeskApp::on_right(
                    Target::Choice {
                        question: None,
                        option: i,
                    },
                    cx,
                ),
            );
            list = list.child(if now {
                card.id(("option", i))
                    .debug_selector(move || format!("option-{i}"))
                    .cursor_pointer()
                    .on_click(cx.listener(move |app, e: &ClickEvent, _, cx| {
                        // Words selected on the card, or its link, are not
                        // a choice.
                        if !app.prose.borrow().claims(e.position()) {
                            app.pick(i, cx)
                        }
                    }))
                    .into_any_element()
            } else {
                card.into_any_element()
            });
        }
        list.children(unattached(
            &self.prose,
            t,
            &ask.options,
            &ask.recommend,
            &by,
        ))
    }

    /// A grill's question: its number hanging where the letters hang, its
    /// options as cards, and, while his words are on it, the field.
    #[allow(clippy::too_many_arguments)]
    pub fn question_section(
        &mut self,
        t: &Theme,
        ask: &Ask,
        i: usize,
        q: &Question,
        active: bool,
        now: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let said = if now {
            self.said(q)
        } else {
            ask.answer
                .as_ref()
                .and_then(|a| a.answers.get(&q.id))
                .map(|a| Said {
                    pick: a
                        .pick
                        .as_ref()
                        .and_then(|p| q.options.iter().position(|o| &o.name == p)),
                    words: a.comment.clone(),
                    rec: a.rec,
                    unclear: false,
                })
                .unwrap_or_default()
        };
        let by = asker(ask);
        let rec = model::recommended(&q.options, &q.recommend);
        let head = div()
            .flex()
            .px(px(tokens::CARD_PAD_X + 1.))
            .child(
                display(t)
                    .flex_none()
                    .w(px(tokens::HANG))
                    .text_color(if active { t.accent } else { t.dim })
                    .child((i + 1).to_string()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(tokens::CARD_LINES))
                    .child(display(t).text_color(t.text).child(readable(
                        &self.prose,
                        t,
                        q.title.trim(),
                        BLOCK,
                    )))
                    .when(
                        !q.question.trim().is_empty() && q.question.trim() != q.title.trim(),
                        |d| {
                            d.child(reading(t).text_color(t.text2).child(readable(
                                &self.prose,
                                t,
                                q.question.trim(),
                                LINE,
                            )))
                        },
                    )
                    .children(ask.said_before(q).map(|said| {
                        div().text_size(px(META)).text_color(t.dim).child(readable(
                            &self.prose,
                            t,
                            said,
                            LINE,
                        ))
                    })),
            )
            // Unclear is said of the question: at its head, on the one his
            // words are on or one he called unclear. Elsewhere it keeps its
            // room unseen, so moving between questions moves nothing.
            .when(now, |d| {
                let shown = active || said.unclear;
                d.child(
                    quiet(t, SharedString::from(format!("unclear-{i}")), "Unclear")
                        .ml(px(GAP_SMALL))
                        .h(px(line(t)))
                        .when(said.unclear, |b| b.text_color(t.needs))
                        .when(!shown, |b| b.opacity(0.))
                        .when(shown, |b| {
                            b.tooltip(kit::tip(crate::views::answer_unclear_tip()))
                                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    app.goto_question(Some(i), cx);
                                    app.toggle_unclear(cx);
                                }))
                        }),
                )
            });
        let head = if now {
            head.id(("question", i))
                .cursor_pointer()
                .on_click(cx.listener(move |app, e: &ClickEvent, _, cx| {
                    if !app.prose.borrow().claims(e.position()) {
                        app.goto_question(Some(i), cx)
                    }
                }))
                .into_any_element()
        } else {
            head.into_any_element()
        };
        let mut cards = div().flex().flex_col().gap(px(tokens::CARD_GAP));
        for (k, o) in q.options.iter().enumerate() {
            let on = said.pick == Some(k);
            let reason = (rec == Some(k))
                .then(|| card_reason(&q.recommend, &o.name, &o.why, &by))
                .flatten();
            let sel = self.prose.clone();
            let card = option_card(&sel, t, &q.options, k, o, reason, on, now).on_popup(
                MouseButton::Right,
                DeskApp::on_right(
                    Target::Choice {
                        question: Some(i),
                        option: k,
                    },
                    cx,
                ),
            );
            cards = cards.child(if now {
                card.id(SharedString::from(format!("q{i}-o{k}")))
                    .cursor_pointer()
                    .on_click(cx.listener(move |app, e: &ClickEvent, _, cx| {
                        if app.prose.borrow().claims(e.position()) {
                            return;
                        }
                        app.goto_question(Some(i), cx);
                        app.pick(k, cx);
                    }))
                    .into_any_element()
            } else {
                card.into_any_element()
            });
        }
        // A recommendation naming no option stands under the cards, or on
        // its own on a question that has none (a picture to pin).
        let unattached = unattached(&self.prose, t, &q.options, &q.recommend, &by);
        let has_cards = !q.options.is_empty() || unattached.is_some();
        let cards = cards.children(unattached);
        // His words on the question, in a field of its own on each one
        // (DESIGN: one free text field per question). The one he is on
        // takes the keyboard; the others hold what he wrote at the same
        // size, so the words moving from one to the next moves nothing: each
        // is as tall as all its words, or as he dragged it (desk-ow4,
        // desk-6ml).
        let words: Option<AnyElement> =
            if now {
                let focused = active && self.words.read(cx).is_focused(window);
                let field = words_box(t, focused)
                    .relative()
                    .min_h(px(self.field_room(i, window)))
                    .id(("words", i))
                    .debug_selector(move || format!("words-{i}"));
                Some(if active {
                    field
                        .cursor_text()
                        .child(self.words_measured())
                        // The room under his words is the field's too: the
                        // caret goes after them.
                        .on_click(cx.listener(|app, e: &ClickEvent, _, cx| {
                            let ClickEvent::Mouse(press) = e else {
                                return;
                            };
                            let words = app.places.borrow().words;
                            if words.is_some_and(|at| press.down.position.y > at.bottom()) {
                                app.words.update(cx, |f, cx| f.caret_to_end(cx));
                                app.aim(crate::app::Aim::Words, cx);
                            }
                        }))
                        .child(self.field_grip(t, i, window, cx))
                        .into_any_element()
                } else {
                    field
                        .cursor_text()
                        .hover(|d| d.border_color(alpha(t.accent, 0.6)))
                        .child(
                            div()
                                .font_family(t.ty.reading)
                                .text_size(px(t.ty.read))
                                .line_height(px(line(t)))
                                .min_h(px(line(t)))
                                .text_color(t.text)
                                .child(said.words.clone()),
                        )
                        .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                            app.goto_question(Some(i), cx)
                        }))
                        .child(self.field_grip(t, i, window, cx))
                        .into_any_element()
                })
            } else if said.unclear {
                Some(
                    div()
                        .px(px(tokens::CARD_PAD_X + 1.))
                        .text_size(px(META))
                        .text_color(t.needs)
                        .child("Unclear: it goes back to be asked again")
                        .into_any_element(),
                )
            } else if !said.words.trim().is_empty() {
                Some(
                    div()
                        .flex()
                        .px(px(tokens::CARD_PAD_X + 1.))
                        .child(div().flex_none().w(px(tokens::HANG)))
                        .child(
                            reading(t)
                                .flex_1()
                                .min_w_0()
                                .text_color(t.text)
                                .child(readable(
                                    &self.prose,
                                    t,
                                    format!("“{}”", said.words.trim()),
                                    LINE,
                                )),
                        )
                        .into_any_element(),
                )
            } else {
                None
            };
        div()
            .flex()
            .flex_col()
            .gap(px(tokens::CARD_GAP + 4.))
            .child(head)
            .when(has_cards, |d| d.child(cards))
            .children(words)
            .into_any_element()
    }

    /// His answer: a card holding his words, the pictures he pasted, and
    /// at its foot the ways to answer, Send last at the right. (Answered
    /// elsewhere stands at the top, away from them.)
    pub fn answer_card(
        &mut self,
        t: &Theme,
        ask: &Ask,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let draft = self.draft();
        let form = ask.form();
        let grill = form == Form::Grill;
        let hands = form == Form::Hands;
        let notice = form == Form::Notice;
        let paper = ask.is_paper();
        let elsewhere_q = grill && draft.at.is_some();
        let focused = self.words.read(cx).is_focused(window);
        let key = if self.config.enter_sends {
            "Enter"
        } else {
            "Ctrl+Enter"
        };
        let told = match (self.config.tell_session, ask.session.trim()) {
            (true, s) if !s.is_empty() => format!(" · tells {s}"),
            _ => String::new(),
        };
        let send_word = if grill {
            let (said, all) = (draft.answered(ask), ask.questions.len());
            format!("Send answer · {said} of {all}")
        } else if hands {
            "Send back".into()
        } else if paper {
            "Send my marks only".into()
        } else {
            "Send answer".into()
        };
        // Send stands ready only once there is something to send: before
        // anything is chosen, written or marked it is a plain button.
        let ready =
            crate::answer::payload(ask, &draft, Verdict::Send, self.numbered().len()).is_ok();
        let send = big(
            button(
                t,
                "send",
                send_word,
                if paper {
                    Kind::Quiet
                } else if hands || !ready {
                    Kind::Plain
                } else {
                    Kind::Primary
                },
            ),
            t,
        )
        .debug_selector(|| "send".into())
        .tooltip(kit::tip(format!("{key}{told}")))
        .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.send(Verdict::Send, cx)));
        let store = self.stores(ask).then(|| {
            big(button(t, "store", "Store answer", Kind::Plain), t)
                .debug_selector(|| "store".into())
                .tooltip(kit::tip("Keep it here, and tell nobody yet · Ctrl+S"))
                .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.store(cx)))
        });
        let running = ask.check.as_ref().is_some_and(|c| c.running);
        let done = hands.then(|| {
            big(
                button(
                    t,
                    "done",
                    if running {
                        "Checking out/…"
                    } else {
                        "Done · check out/"
                    },
                    Kind::Primary,
                ),
                t,
            )
            .debug_selector(|| "done".into())
            .when(running, |b| b.opacity(0.6))
            .tooltip(kit::tip(
                "The desk checks what you put in out/; a pass answers the job",
            ))
            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.hands_done(cx)))
        });
        let good = (form == Form::Open).then(|| {
            big(
                button(
                    t,
                    "good",
                    if paper { "Move on" } else { "Looks good" },
                    if paper { Kind::Primary } else { Kind::Plain },
                ),
                t,
            )
            .debug_selector(|| "good".into())
            .tooltip(kit::tip(
                "Accept it as it is; your words and marks, if any, go with it",
            ))
            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.send(Verdict::LooksGood, cx)))
        });
        let again = paper.then(|| {
            big(button(t, "again", "Another round", Kind::Plain), t)
                .debug_selector(|| "again".into())
                .tooltip(kit::tip(
                    "Send it back to be worked on, as your marks and words say",
                ))
                .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.send(Verdict::SendBack, cx)))
        });
        let close = notice.then(|| {
            big(button(t, "close-work", "Close work", Kind::Primary), t)
                .debug_selector(|| "close-work".into())
                .tooltip(kit::tip(format!(
                    "Closes this notice for good, after a moment to undo, and ends the sessions named above; your words are kept with the work · {key}",
                )))
                .on_click(
                    cx.listener(|app, _: &ClickEvent, _, cx| app.send(Verdict::CloseWork, cx)),
                )
        });
        let back = notice.then(|| {
            big(button(t, "send-back", "Send back", Kind::Plain), t)
                .debug_selector(|| "send-back".into())
                .tooltip(kit::tip(format!(
                    "The work is not done: your words and marks say why{told}"
                )))
                .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.send(Verdict::SendBack, cx)))
        });
        let rest = grill.then(|| {
            big(button(t, "rest", "Rest as recommended", Kind::Plain), t)
                .debug_selector(|| "rest".into())
                .tooltip(kit::tip(
                    "Every question you left takes the agent's recommendation",
                ))
                .on_click(
                    cx.listener(|app, _: &ClickEvent, _, cx| app.send(Verdict::GrillRest, cx)),
                )
        });
        // Hands: the job's folders, above the card.
        let links: Vec<AnyElement> = if hands {
            [("in", "Open in/"), ("out", "Open out/"), ("guide", "Guide")]
                .into_iter()
                .filter_map(|(side, words)| {
                    ask.links.get(side).cloned().map(|url| {
                        chip(
                            t,
                            SharedString::from(format!("link-{side}")),
                            words,
                            false,
                            None,
                        )
                        .tooltip(kit::tip(url.clone()))
                        .on_click(move |_, _, cx| cx.open_url(&url))
                        .into_any_element()
                    })
                })
                .collect()
        } else {
            vec![]
        };
        let files = self.files_button(t, draft.attachments.len(), cx);
        // On a grill whose words are on a question, the round's own words
        // wait here, a click away.
        let words: AnyElement = if elsewhere_q {
            div()
                .id("round-words")
                .debug_selector(|| "round-words".into())
                .flex_none()
                .px(px(tokens::CARD_PAD_X))
                .pt(px(tokens::FIELD_PAD_Y + 2.))
                .font_family(t.ty.reading)
                .text_size(px(t.ty.read))
                .line_height(px(line(t)))
                .text_color(t.dim)
                .max_h(px(tokens::FIELD_PAD_Y
                    + 2.
                    + tokens::WORDS_MIN_LINES * line(t)))
                .overflow_hidden()
                .cursor_pointer()
                .child(if draft.words.trim().is_empty() {
                    crate::app::round_hint(ask).to_string()
                } else {
                    draft.words.trim().to_string()
                })
                .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.goto_question(None, cx)))
                .into_any_element()
        } else {
            div()
                .px(px(tokens::CARD_PAD_X))
                .pt(px(tokens::FIELD_PAD_Y + 2.))
                .child(self.words_measured())
                .into_any_element()
        };
        // Read from the right, the way he answers: the main way first at
        // the right, the others beside it, and in a narrow column what
        // does not fit wraps to the line under it, at the right too. The
        // main way never moves.
        // His marks and words, the part that grows, measured so a drag of
        // the top edge starts where it stands.
        let room = self.answer_room(window, t, cx);
        let (seen, me) = (self.answer_seen.clone(), cx.entity());
        let grown = div()
            .relative()
            .max_h(px(room.whole))
            .flex()
            .flex_col()
            .gap(px(GAP_SMALL))
            .children(self.mark_rows(t, ask, cx))
            .child(words)
            .child(
                gpui::canvas(
                    move |bounds, window, cx| {
                        seen.set(f32::from(bounds.size.height));
                        // Shared out again once a mark or a line came or went,
                        // or the ask above has other room.
                        let (t, me) = (ahjo_app_kit::theme::theme(cx), me.read(cx));
                        if me.answer_room(window, t, cx).differs(&room) {
                            window.defer(cx, |window, _| window.refresh());
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            );
        let grip = self.answer_grip(t, room, window, cx);
        let foot = div()
            .flex()
            .flex_row_reverse()
            .flex_wrap()
            .items_center()
            .gap(px(GAP_SMALL))
            .px(px(tokens::FOOT_PAD))
            .pb(px(tokens::FOOT_PAD))
            .map(|d| {
                if notice {
                    d.children(close).children(back)
                } else if paper {
                    d.children(good).children(again).child(send).children(store)
                } else {
                    d.child(send).children(store).children(done).children(good)
                }
            })
            .children(rest)
            .children(files.map(|b| div().flex().flex_1().child(b)));
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(GAP_SMALL))
            .px(px(tokens::COLUMN_PAD))
            .pt(px(tokens::BEFORE_ANSWER))
            .pb(px(tokens::COLUMN_PAD))
            // Over the ask's card as it opens out of its row.
            .bg(t.surface)
            .when(!links.is_empty(), |d| {
                d.child(div().flex().flex_wrap().gap(px(GAP_SMALL)).children(links))
            })
            .children(ask.check.as_ref().map(|c| check_block(&self.prose, t, c)))
            .children(notice.then(|| self.ends_block(t)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(GAP_SMALL))
                    .rounded(px(tokens::CARD_RADIUS))
                    .border_1()
                    .border_color(if focused && !elsewhere_q {
                        t.accent
                    } else {
                        t.divider
                    })
                    .bg(t.raised)
                    .relative()
                    .child(grown)
                    .child(foot)
                    .child(grip),
            )
            .into_any_element()
    }
}

impl DeskApp {
    /// His words' field: his card is thrown from where it stands.
    fn words_measured(&self) -> Div {
        let places = self.places.clone();
        div()
            .relative()
            .child(crate::moving::measured(move |at| {
                places.borrow_mut().words = Some(at);
            }))
            .child(self.words.clone())
    }

    /// What Close work ends and what stays, over the card its button is in.
    /// A long list scrolls in its own room.
    fn ends_block(&self, t: &Theme) -> AnyElement {
        use crate::closing::Ends;
        let says = |words: String| {
            div()
                .debug_selector(|| "ends-said".into())
                .text_color(t.text2)
                .child(readable(&self.prose, t, words, BLOCK))
                .into_any_element()
        };
        let body = match self.ends() {
            None | Some(Ends::Reading) => {
                says("Reading which sessions Close work would end…".into())
            }
            Some(Ends::Failed(why)) => says(format!("Close work ends no session: {why}")),
            Some(Ends::Read(all)) if all.is_empty() => {
                says("No session is running for this work.".into())
            }
            Some(Ends::Read(all)) => {
                let (ends, stay): (Vec<_>, Vec<_>) = all.iter().partition(|s| s.ends);
                let ends = match ends.is_empty() {
                    true => vec!["no session".to_string()],
                    false => ends.iter().map(|s| s.name.clone()).collect(),
                };
                let stay = stay.iter().map(|s| format!("{}: {}", s.name, s.why));
                let part = |label: &'static str, lines: Vec<String>| {
                    (!lines.is_empty()).then(|| {
                        div()
                            .flex()
                            .gap(px(tokens::CARD_PAD_X))
                            .child(
                                div()
                                    .flex_none()
                                    .w(px(tokens::ENDS_LABEL))
                                    .text_color(t.dim)
                                    .child(label),
                            )
                            .child(
                                div().flex_1().min_w_0().text_color(t.text).children(
                                    lines
                                        .into_iter()
                                        .map(|l| div().child(readable(&self.prose, t, l, LINE))),
                                ),
                            )
                    })
                };
                div()
                    .debug_selector(|| "ends-read".into())
                    .flex()
                    .flex_col()
                    .gap(px(tokens::CARD_LINES))
                    .children(part("Close work ends", ends))
                    .children(part("Stays", stay.collect()))
                    .into_any_element()
            }
        };
        ahjo_app_kit::widgets::pane::scroll("ends")
            .flex_none()
            .max_h(px(tokens::MARKS_MAX_H))
            .text_size(px(META))
            .child(body)
            .into_any_element()
    }
}

/// A recommendation that names none of the options stands after them,
/// signed; one that names an option sits on its card instead.
fn unattached(
    sel: &RefCell<Selectable>,
    t: &Theme,
    options: &[Choice],
    recommend: &str,
    by: &str,
) -> Option<Div> {
    (!recommend.trim().is_empty() && model::recommended(options, recommend).is_none()).then(|| {
        signed(sel, t, recommend, by)
            .mt(px(tokens::CARD_GAP))
            .px(px(tokens::CARD_PAD_X + 1.))
    })
}

/// One line of his words as the field sets them, so words written and
/// words being written stand the same height.
pub(crate) fn line(t: &Theme) -> f32 {
    f32::from(ahjo_app_kit::widgets::field::line_height(t.ty.read))
}

/// The edge around his words on a grill's question: the accent while
/// they are being written.
fn words_box(t: &Theme, focused: bool) -> Div {
    div()
        .px(px(tokens::CARD_PAD_X))
        .py(px(tokens::FIELD_PAD_Y))
        .rounded(px(tokens::CARD_RADIUS))
        .border_1()
        .border_color(if focused { t.accent } else { t.divider })
}

/// What stands around his marks and words in the answer: the words' head
/// room, and with marks the line under them and the gap after it.
fn around(marks: f32) -> f32 {
    let under_marks = if marks > 0. { 1. + GAP_SMALL } else { 0. };
    tokens::FIELD_PAD_Y + 2. + under_marks
}

/// The room his marks and words share in the answer.
#[derive(Clone, Copy)]
pub(crate) struct AnswerRoom {
    /// The tallest they stand together.
    whole: f32,
    /// The tallest his words stand in it.
    pub(crate) words: f32,
    /// How tall they would be with all of them in sight.
    needs: f32,
    /// The least and the most he may drag them to.
    range: (f32, f32),
}

impl AnswerRoom {
    fn differs(&self, other: &Self) -> bool {
        let sizes = |it: &Self| [it.whole, it.words, it.needs, it.range.0, it.range.1];
        let pairs = sizes(self).into_iter().zip(sizes(other));
        pairs.into_iter().any(|(a, b)| (a - b).abs() >= 1.)
    }
}

/// The tallest a question's field is dragged.
fn field_most(window: &Window) -> f32 {
    f32::from(window.viewport_size().height) * tokens::ANSWER_MOST
}

/// A button at the answer's size, in the Desk's own face, whatever the
/// world: what is done to the answer reads as the Desk's.
fn big(b: Stateful<Div>, _: &Theme) -> Stateful<Div> {
    b.h(px(tokens::SEND_H))
        .px(px(tokens::CARD_PAD_X))
        .font_family(ahjo_app_kit::theme::FAMILY)
        .text_size(px(META))
}

/// A quiet way out, in the reading face.
fn quiet(t: &Theme, id: impl Into<gpui::ElementId>, words: &'static str) -> Stateful<Div> {
    button(t, id, words, Kind::Quiet)
        .h(px(tokens::SEND_H))
        .font_family(t.ty.reading)
        .text_size(px(t.ty.read))
        .text_color(t.dim)
}

impl DeskApp {
    /// His marks, at the head of his answer: each its number as the
    /// picture draws it and his words on it. They are written beside the
    /// mark: a click goes there and opens its note.
    ///
    /// However many there are, they scroll within [`Self::answer_room`], so
    /// the words and the ways to answer under them stay on the window.
    fn mark_rows(&mut self, t: &Theme, ask: &Ask, cx: &mut Context<Self>) -> Option<Div> {
        // Marks on the document's words are on the paper, not listed.
        let mut numbered = self.numbered();
        numbered.retain(|(_, m)| !m.on_text());
        if numbered.is_empty() {
            return None;
        }
        let doc = ask.doc.as_ref().map(|d| d.text.as_str());
        let items = self.items();
        let mut rows = div()
            .flex()
            .flex_col()
            .pt(px(tokens::FOOT_PAD))
            .pb(px(tokens::FOOT_PAD));
        for (n, m) in numbered {
            let on = self.selected.as_deref() == Some(&m.id);
            let place = m
                .media
                .as_ref()
                .and_then(|id| items.iter().find(|i| &i.media.id == id))
                .filter(|i| !i.tag.is_empty())
                .map(|i| format!("{} · ", i.tag))
                .unwrap_or_default();
            let what = format!("{place}{}", marks::what(&m, doc));
            let id = m.id.clone();
            let gone = m.id.clone();
            let words: AnyElement = if m.text.trim().is_empty() {
                reading(t).text_color(t.dim).child(what).into_any_element()
            } else {
                reading(t)
                    .text_color(t.text)
                    .line_clamp(2)
                    .child(m.text.trim().to_string())
                    .into_any_element()
            };
            rows = rows.child(
                div()
                    .id(SharedString::from(format!("mark-{}", m.id)))
                    .debug_selector({
                        let id = m.id.clone();
                        // The answer's list; the conversation's is `mark-{id}`.
                        move || format!("answer-mark-{id}")
                    })
                    .flex()
                    .items_start()
                    .gap(px(tokens::MARK_GAP))
                    .px(px(tokens::CARD_PAD_X))
                    .py(px(tokens::MARK_PAD_Y))
                    .cursor_pointer()
                    .when(on, |d| d.bg(t.accent_soft()))
                    .hover(|d| d.bg(t.accent_soft()))
                    .child(
                        div()
                            .flex_none()
                            .h(px(t.ty.read * ty::READ_LEADING))
                            .flex()
                            .items_center()
                            .child(number(t, n, rgb(tokens::ink(m.color.as_deref())))),
                    )
                    .child(div().flex_1().min_w_0().child(words))
                    .when(on, |d| {
                        d.child(quiet(t, "drop-mark", "Remove").on_click(cx.listener(
                            move |app, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                app.delete_mark(&gone, cx)
                            },
                        )))
                    })
                    .on_popup(
                        MouseButton::Right,
                        DeskApp::on_right(Target::Mark(m.id.clone()), cx),
                    )
                    .on_click(
                        cx.listener(move |app, _: &ClickEvent, _, cx| app.open_mark(&id, cx)),
                    ),
            );
        }
        Some(
            div()
                .min_h_0()
                .flex()
                .flex_col()
                .border_b_1()
                .border_color(t.rule())
                .child(
                    pane::scroll("answer-marks")
                        .debug_selector(|| "answer-marks".into())
                        .track_scroll(&self.marks_scroll)
                        .child(rows),
                ),
        )
    }

    /// How tall his marks listed in the answer are in whole; none without.
    fn marks_tall(&self) -> f32 {
        let is_listed = self.numbered().iter().any(|(_, mark)| !mark.on_text());
        let scroll = &self.marks_scroll;
        let whole = scroll.bounds().size.height + scroll.max_offset().y;
        if is_listed { f32::from(whole) } else { 0. }
    }

    /// How tall what his words stand in is in whole. On a question it holds
    /// the round's own words, which are all in sight.
    fn words_tall(&self, cx: &gpui::App) -> f32 {
        match self.draft().at {
            Some(_) => {
                let marks = self.marks_tall();
                let shown = f32::from(self.marks_scroll.bounds().size.height).min(marks);
                self.answer_seen.get() - around(marks) - shown
            }
            None => f32::from(self.words.read(cx).text_height()),
        }
    }

    /// How tall his marks and words stand with all of them in sight, as last
    /// drawn.
    fn answer_needs(&self, cx: &gpui::App) -> f32 {
        let marks = self.marks_tall();
        around(marks) + marks + self.words_tall(cx)
    }

    /// The room his marks and words have in the answer: as he dragged its top
    /// edge, else a share of the window.
    pub(crate) fn answer_room(&self, window: &Window, t: &Theme, cx: &gpui::App) -> AnswerRoom {
        let tall = f32::from(window.viewport_size().height);
        let (marks, words) = (self.marks_tall(), self.words_tall(cx));
        let around = around(marks);
        let least =
            around + marks.min(tokens::MARKS_MIN_H) + words.min(tokens::WORDS_MIN_LINES * line(t));
        // What the ask above can spare; nothing is known before it is drawn.
        let most = match self.ask_seen.get() {
            0. => tall * tokens::ANSWER_MOST,
            ask => {
                (self.answer_seen.get() + ask - tokens::ASK_MIN_H).min(tall * tokens::ANSWER_MOST)
            }
        };
        let most = most.max(least);
        let chosen = self.config.answer_h;
        let whole = chosen.unwrap_or(tall * tokens::ANSWER_SHARE);
        let whole = whole.clamp(least, most);
        let enough = tokens::WORDS_LINES * line(t);
        let words = tokens::words_room(whole - around, marks, enough);
        AnswerRoom {
            whole,
            words: if chosen.is_some() {
                words
            } else {
                words.min(enough)
            },
            needs: self.answer_needs(cx),
            range: (least, most),
        }
    }

    /// How tall question `i`'s field stands at least: as he dragged it,
    /// within what the window has room for now.
    fn field_room(&self, i: usize, window: &Window) -> f32 {
        let dragged = self
            .draft_key()
            .and_then(|at| self.fields_dragged.get(&(at, i)));
        dragged.map_or(0., |tall| tall.min(field_most(window)))
    }

    /// The foot of question `i`'s field, dragged to make it taller; a double
    /// click leaves it as tall as his words again.
    fn field_grip(
        &self,
        t: &Theme,
        i: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(at) = self.draft_key() else {
            return div().into_any_element();
        };
        let me = cx.entity().downgrade();
        let seen = self.fields_seen.clone();
        let tall = seen.borrow().get(&i).copied().unwrap_or_default();
        let least = line(t) + 2. * tokens::FIELD_PAD_Y;
        let sizing = Sizing {
            drawn: tall,
            kept: self.fields_dragged.get(&(at.clone(), i)).copied(),
            range: (least, field_most(window).max(tall)),
        };
        let (id, edge) = (format!("grip-words-{i}"), grip::Edge::Bottom);
        let grip = grip::within(t, id, edge, sizing, window, cx, move |h, _, _, cx| {
            let _ = me.update(cx, |app, cx| app.size_field((at.clone(), i), h, cx));
        });
        div()
            .absolute()
            // Over the border too, which is part of the height.
            .inset(px(-1.))
            .child(crate::moving::measured(move |at| {
                seen.borrow_mut().insert(i, f32::from(at.size.height));
            }))
            .child(grip)
            .into_any_element()
    }

    /// The answer's top edge, dragged to make his marks and words taller
    /// or shorter; a double click puts them back at their share of the
    /// window.
    fn answer_grip(
        &self,
        t: &Theme,
        room: AnswerRoom,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> gpui::Deferred {
        let (least, most) = room.range;
        let sizing = Sizing {
            drawn: self.answer_seen.get(),
            kept: self.config.answer_h,
            // With all of them in sight, more room shows nothing more.
            range: (least, most.min(room.needs)),
        };
        let keeps = Self::on_sized(cx, |config| &mut config.answer_h);
        let edge = grip::Edge::Top;
        grip::grip(t, "grip-answer", edge, sizing, window, cx, keeps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The session that posted the ask names the agent, before `asked_by`;
    /// without either, "the agent".
    #[test]
    fn the_asker_is_the_agents_session() {
        let mut ask = Ask {
            asked_by: "perttu".into(),
            session: "claude-korpi-lead".into(),
            ..Default::default()
        };
        assert_eq!(asker(&ask), "claude-korpi-lead");
        ask.session = " ".into();
        assert_eq!(asker(&ask), "perttu");
        for unnamed in ["", ahjo_desk_contract::AN_AGENT] {
            ask.asked_by = unnamed.into();
            assert_eq!(asker(&ask), "the agent");
        }
    }
}
