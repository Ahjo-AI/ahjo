//! Drawing the page: its head (the week shown and how to move it, the
//! week or the agenda, the kinds shown, search, New, and Refresh in its
//! menu) over the
//! week as a calendar of every operation's times, or the same times as a
//! list by day. A kind is told by its mark's shape, a time's state by its
//! colour; a time that has happened is filled, one coming is outlined.

use std::collections::BTreeSet;

use ahjo_app_kit::frame::Status;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::{OpensPopup, OpensPopupOnClick, Spot};
use ahjo_app_kit::theme::{Theme, alpha, size, theme};
use ahjo_app_kit::widgets::calendar::{self, Frame, Item, place};
use ahjo_app_kit::widgets::kit::{self, Kind as Button};
use ahjo_app_kit::widgets::pane;
use gpui::{
    AnyElement, App, Context, Div, FocusHandle, FontWeight, Hsla, KeyDownEvent, MouseButton,
    SharedString, Stateful, Window, div, prelude::*, px,
};
use jiff::{SignedDuration, Timestamp};

use crate::ops::{Band, Kind, Occurrence, OperationKey, Ops, State};
use crate::page::{Look, Pressed, STEP, ScheduledPage, local};
use crate::readings::{Coverage, Problem};
use crate::tokens::*;

/// The head's acts that give way when it is narrow: each kind shown or
/// hidden, and the week or the agenda.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum HeadAct {
    Kind(Kind),
    Look(Look),
}

impl HeadAct {
    const ALL: [HeadAct; 4] = [
        HeadAct::Kind(Kind::Prompt),
        HeadAct::Kind(Kind::Timer),
        HeadAct::Look(Look::Week),
        HeadAct::Look(Look::Agenda),
    ];

    fn id(self) -> &'static str {
        match self {
            HeadAct::Kind(Kind::Prompt) => "operations-kind-Prompts",
            HeadAct::Kind(Kind::Timer) => "operations-kind-Timers",
            HeadAct::Look(Look::Week) => "operations-week",
            HeadAct::Look(Look::Agenda) => "operations-agenda",
        }
    }

    fn label(self) -> &'static str {
        match self {
            HeadAct::Kind(kind) => kind.plural(),
            HeadAct::Look(Look::Week) => "Week",
            HeadAct::Look(Look::Agenda) => "Agenda",
        }
    }
}

impl Render for ScheduledPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx).clone();
        self.keys_to_list(window, cx);
        let ops = self.shown_ops();
        let query = self.fields.search.read(cx).text.clone();
        let shown: BTreeSet<OperationKey> = ops
            .shown(&query, &self.kinds)
            .into_iter()
            .map(|o| o.key.clone())
            .collect();
        let head = self.head(&t, &ops, cx);
        let body = if ops.operations.is_empty() && self.readings.first_reading() {
            pane::empty(&t, "Reading what runs on its own…", None).into_any_element()
        } else if self.host.nodes(cx).is_empty() {
            pane::vacant(&t, "Not connected to the node.", None).into_any_element()
        } else if ops.operations.is_empty() && self.readings.problems().is_empty() {
            let new = kit::button(&t, "scheduled-empty-new", "New prompt", Button::Primary)
                .on_popup(MouseButton::Left, self.opens_new(cx));
            pane::vacant(
                &t,
                "Nothing runs on its own here yet. Schedule a prompt to send to your \
                 sessions, once or again and again.",
                Some(new.into_any_element()),
            )
            .into_any_element()
        } else {
            match self.look {
                Look::Week => self.week(&t, &ops, &shown, cx),
                Look::Agenda => self.agenda(&t, &ops, &shown, cx),
            }
        };
        let problems = self.readings.problems();
        div()
            .id("scheduled")
            .size_full()
            .flex()
            .flex_col()
            .bg(t.bg)
            .text_color(t.text)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|page, e: &KeyDownEvent, window, cx| page.key(e, window, cx)))
            .child(head)
            .when(!problems.is_empty(), |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(size::HEAD_PAD))
                        .py(px(size::LABEL_BOTTOM))
                        .border_b_1()
                        .border_color(t.divider)
                        .flex()
                        .flex_col()
                        .children(
                            problems
                                .into_iter()
                                .enumerate()
                                .map(|(i, p)| self.problem(&t, i, p, cx)),
                        ),
                )
            })
            .child(
                div()
                    .track_focus(&self.times)
                    // A press goes where it is seen: nothing scrolls for it.
                    .capture_any_mouse_down(cx.listener(|page, _, _, _| page.follow.set(false)))
                    .flex_1()
                    .min_h_0()
                    .child(body),
            )
    }
}

impl ScheduledPage {
    /// What the last action came to, or why it failed.
    pub(crate) fn notices(&self, t: &Theme) -> Vec<Div> {
        let line = |text: &String, colour| {
            let selector = format!("scheduled-banner-{text}");
            div()
                .debug_selector(move || selector)
                .whitespace_normal()
                .text_color(colour)
                .child(text.clone())
        };
        let mut out = vec![];
        if let Some(e) = &self.state.error {
            out.push(line(e, t.error));
        }
        if let Some(n) = &self.state.notice {
            out.push(line(n, t.text2));
        }
        out
    }

    /// One thing that could not be read: what is missing, and behind Why
    /// what the node said of it, as it came.
    fn problem(&self, t: &Theme, i: usize, p: Problem, cx: &mut Context<Self>) -> Div {
        let open = self.why_open;
        let words = p.words;
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(size::HEAD_GAP))
                    .debug_selector(|| "operations-problem".into())
                    .text_color(t.error)
                    .child(ahjo_app_kit::widgets::select::label(("problem", i), words))
                    .child(
                        kit::button(t, ("problem-why", i), "Why", Button::Quiet)
                            .debug_selector(|| "operations-problem-why".into())
                            .tooltip(kit::tip(match open {
                                true => "Hide what the node said",
                                false => "Show what the node said",
                            }))
                            .on_click(cx.listener(|page, _, _, cx| {
                                page.why_open = !page.why_open;
                                cx.notify();
                            })),
                    ),
            )
            .when(open, |d| {
                d.children(p.detail.into_iter().enumerate().map(|(n, said)| {
                    div()
                        .debug_selector(|| "operations-problem-detail".into())
                        .whitespace_normal()
                        .text_color(t.text2)
                        .text_size(px(size::SMALL))
                        .child(ahjo_app_kit::widgets::select::label(
                            SharedString::from(format!("problem-{i}-{n}")),
                            said,
                        ))
                }))
            })
    }

    /// How many of a kind there are, as far as they were read: "3", "3+"
    /// where some may be missing, and "?" rather than none where none
    /// could be read.
    fn count(&self, ops: &Ops, kind: Kind) -> String {
        let n = ops.operations.iter().filter(|o| o.key.kind == kind).count();
        match (self.readings.coverage(kind), n) {
            (Coverage::Partial | Coverage::Unread, 0) => "?".into(),
            (Coverage::Partial | Coverage::Unread, n) => format!("{n}+"),
            _ => n.to_string(),
        }
    }

    /// What a press on one of `key`'s sends, bands or lines does: its
    /// details card, beside what was pressed.
    fn opens_card(
        &self,
        key: OperationKey,
        pressed: Option<Pressed>,
        cx: &mut Context<Self>,
    ) -> impl Fn(Spot, &mut Window, &mut App) + 'static {
        let page = cx.entity().downgrade();
        move |spot, window, cx| {
            let _ = page.update(cx, |p, cx| {
                p.open_card(key.clone(), pressed, spot, window, cx)
            });
        }
    }

    /// The head: the week shown and the ways to move it, how it is shown,
    /// what is shown, and New.
    fn head(&self, t: &Theme, ops: &Ops, cx: &mut Context<Self>) -> Div {
        let days = self.days();
        let (a, b) = (days.date(0), days.date(days.count - 1));
        // The year only when the week is not in this one.
        let this_year =
            a.year() == b.year() && a.year() == jiff::Zoned::now().with_time_zone(local()).year();
        let range = if a.month() == b.month() && this_year {
            format!("{} – {} {}", a.day(), b.day(), b.strftime("%B"))
        } else if a.month() == b.month() {
            format!("{} – {} {}", a.day(), b.day(), b.strftime("%B %Y"))
        } else if this_year {
            format!("{} – {}", a.strftime("%-d %b"), b.strftime("%-d %b"))
        } else if a.year() == b.year() {
            format!("{} – {}", a.strftime("%-d %b"), b.strftime("%-d %b %Y"))
        } else {
            format!("{} – {}", a.strftime("%-d %b %Y"), b.strftime("%-d %b %Y"))
        };
        let this_week = self.days().first == crate::page::this_week().first;
        // The kinds and the looks give way to a narrow head (the panel
        // open beside the page), into its "…" menu, before the week's
        // dates, search and New do.
        let acts = HeadAct::ALL
            .into_iter()
            .map(|act| {
                let id = act.id();
                let button = match act {
                    HeadAct::Look(l) => kit::option(t, id, act.label(), self.look == l),
                    HeadAct::Kind(kind) => {
                        let on = self.kinds.contains(&kind);
                        let n = self.count(ops, kind);
                        let name = format!("operations-count-{}-{n}", kind.plural());
                        kit::button(t, id, "", Button::Quiet)
                            .gap(px(size::HEAD_GAP))
                            .child(kind_mark(t, kind, if on { t.text2 } else { t.dim }, on))
                            .child(
                                div()
                                    .debug_selector(move || name)
                                    .text_color(if on { t.text } else { t.dim })
                                    .when(!on, |d| d.line_through())
                                    .child(format!("{} {n}", kind.plural())),
                            )
                    }
                };
                let button = button
                    .debug_selector(move || id.into())
                    .tooltip(kit::tip(self.tip(act)))
                    .on_click(cx.listener(move |page, _, _, cx| page.head_act(act, cx)));
                (act, button)
            })
            .collect();
        let fold = self.head_fold.clone();
        pane::head(t)
            .child(
                kit::button(t, "operations-today", "Today", Button::Plain)
                    .debug_selector(|| "operations-today".into())
                    .tooltip(kit::tip("This week (T)"))
                    .when(this_week, |b| b.text_color(t.dim))
                    .on_click(cx.listener(|page, _, _, cx| page.today(cx))),
            )
            .child(
                pane::act(t, "operations-back", "‹")
                    .debug_selector(|| "operations-back".into())
                    .tooltip(kit::tip("The week before (←)"))
                    .on_click(cx.listener(|page, _, _, cx| page.step_week(-1, cx))),
            )
            .child(
                pane::act(t, "operations-on", "›")
                    .debug_selector(|| "operations-on".into())
                    .tooltip(kit::tip("The week after (→)"))
                    .on_click(cx.listener(|page, _, _, cx| page.step_week(1, cx))),
            )
            .child(
                div()
                    .flex_1()
                    .flex_basis(px(RANGE_LEAST))
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_weight(FontWeight::BOLD)
                    .debug_selector(move || format!("operations-range-{a}"))
                    .child(range),
            )
            .child(pane::folding(&fold, acts))
            .child(
                div()
                    .debug_selector(|| "operations-search".into())
                    .w(px(SEARCH_W))
                    .flex_none()
                    .child(self.fields.search.clone()),
            )
            .child(
                kit::button(t, "scheduled-new", "New", Button::Primary)
                    .debug_selector(|| "scheduled-new".into())
                    .child(self.new_button.track())
                    .tooltip(kit::tip("New prompt (N), or press a time on the week"))
                    .on_popup(MouseButton::Left, self.opens_new(cx)),
            )
            .child(
                pane::act(t, "operations-more", "…")
                    .debug_selector(|| "operations-more".into())
                    .tooltip(kit::tip(
                        "Read timers again, and what the head has no room for",
                    ))
                    .on_popup(
                        MouseButton::Left,
                        self.host
                            .menu_from(cx.entity().downgrade(), move |page, _, cx| {
                                let me = cx.entity().downgrade();
                                let refresh = me.clone();
                                let rows = vec![MenuRow::new("Refresh", move |_, cx| {
                                    let _ = refresh.update(cx, |p, cx| p.read_all(cx));
                                })];
                                // Folded, each kind shows whether it is shown, and
                                // the looks which one is.
                                let folded = |act: HeadAct| {
                                    let me = me.clone();
                                    let on = match act {
                                        HeadAct::Kind(kind) => page.kinds.contains(&kind),
                                        HeadAct::Look(l) => page.look == l,
                                    };
                                    let row = MenuRow::new(act.label(), move |_, cx| {
                                        let _ = me.update(cx, |p, cx| p.head_act(act, cx));
                                    })
                                    .checked(on);
                                    match act {
                                        HeadAct::Look(_) => row.chord("A"),
                                        HeadAct::Kind(_) => row,
                                    }
                                };
                                fold.menu(folded, rows)
                            }),
                    ),
            )
    }

    /// What a head act does, as its tip and its row in the menu say.
    fn tip(&self, act: HeadAct) -> String {
        match act {
            HeadAct::Kind(kind) => {
                let act = match self.kinds.contains(&kind) {
                    true => "Hide",
                    false => "Show",
                };
                let kinds = kind.plural().to_lowercase();
                match self.readings.coverage(kind) {
                    Coverage::Partial => format!("{act} {kinds}. Some could not be read."),
                    Coverage::Unread => format!("{act} {kinds}. Not all are read yet."),
                    _ => format!("{act} {kinds}"),
                }
            }
            HeadAct::Look(Look::Week) => "The week as a calendar (A)".into(),
            HeadAct::Look(Look::Agenda) => "The week as a list by day (A)".into(),
        }
    }

    fn head_act(&mut self, act: HeadAct, cx: &mut Context<Self>) {
        match act {
            HeadAct::Kind(kind) => self.flip_kind(kind, cx),
            HeadAct::Look(l) if self.look != l => self.flip_look(cx),
            HeadAct::Look(_) => {}
        }
    }

    /// The week: each day its hours, the operations' times placed in them,
    /// the frequent ones as a band a day over the hours.
    fn week(
        &self,
        t: &Theme,
        ops: &Ops,
        shown: &BTreeSet<OperationKey>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let days = self.days();
        let mut marked: Vec<&Occurrence> = ops
            .occurrences
            .iter()
            .filter(|o| shown.contains(&o.key) && ops.marked(o))
            .collect();
        // While a move is asked about, where its sends were before it: a
        // dashed ghost each, after the sends drawn.
        let read = self.readings.ops();
        let ghosts = self.ghosts(&read, ops);
        let drawn = marked.len();
        marked.extend(ghosts.iter().filter(|o| shown.contains(&o.key)));
        let spans: Vec<(usize, Timestamp, Timestamp)> = marked
            .iter()
            .enumerate()
            .map(|(i, o)| (i, o.start, o.end))
            .collect();
        let hour = self.calendar.hour();
        let items = place(&days, &spans, SignedDuration::from_mins(LEAST_MINUTES))
            .into_iter()
            .map(|placed| {
                let o = marked[placed.key];
                if placed.key >= drawn {
                    return Item {
                        placed: placed.with_key((o.key.clone(), o.start)),
                        element: ghost(t, ops, o).into_any_element(),
                        moves: None,
                    };
                }
                let height = placed.height * hour * 24.;
                let movable = self.moves(&o.key, o.start);
                // One that moves shows a hand; the rest the pointer, so a
                // send that will not move says so before a drag.
                let element = self
                    .occurrence(t, ops, o, height, cx)
                    .when(movable, |d| d.cursor_grab())
                    .into_any_element();
                // A dragged send is named by itself, not by its place in
                // `marked`, which a list read during the drag reorders.
                let send = (o.key.clone(), o.start);
                let moves = movable.then(|| calendar::Moving {
                    key: send.clone(),
                    name: ops.operation(&o.key).map_or_else(
                        || SharedString::from(o.key.id.clone()),
                        |op| SharedString::from(op.name.clone()),
                    ),
                    minutes: LEAST_MINUTES as u32,
                });
                Item {
                    placed: placed.with_key(send),
                    element,
                    moves,
                }
            })
            .collect();
        let bands = (0..days.count)
            .map(|day| {
                ops.bands_on(days.start_of(day))
                    .filter(|band| shown.contains(&band.key))
                    .map(|band| {
                        let key = band.key.clone();
                        let colour = if band.failed > 0 { t.error } else { t.text2 };
                        let paused =
                            (ops.operation(&key)).is_some_and(|op| op.state == State::Paused);
                        div()
                            .id(SharedString::from(format!(
                                "band-{}-{}-{day}",
                                band.key.node, band.key.id
                            )))
                            .debug_selector({
                                let s = format!("band-{}", band.key.id);
                                move || s
                            })
                            .size_full()
                            .flex()
                            .items_center()
                            .gap(px(size::HEAD_GAP))
                            .px(px(size::HEAD_GAP))
                            .rounded(px(size::RADIUS))
                            .bg(alpha(t.text2, PAST_FILL / 2.))
                            .border_1()
                            .border_color(gpui::transparent_black())
                            .tab_index(0)
                            .focus(|s| s.border_color(t.accent))
                            .cursor_pointer()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_size(px(size::SMALL))
                            .tooltip(kit::tip(format!("{} · {}", band.name, band.words)))
                            .child(kind_mark(t, key.kind, colour, true))
                            .when(paused, |d| d.child(pause_mark(t, &key.id)))
                            .child(div().text_color(t.text).child(band.name.clone()))
                            .child(band_counts(t, band))
                            .on_popup(
                                MouseButton::Right,
                                self.opens_menu(key.clone(), Some(Pressed::Day(band.from)), cx),
                            )
                            .on_popup_click(self.opens_card(key, Some(Pressed::Day(band.from)), cx))
                            .into_any_element()
                    })
                    .collect()
            })
            .collect();
        let me = cx.entity().downgrade();
        let moved = me.clone();
        let on_move: calendar::OnMove<(OperationKey, Timestamp)> =
            std::rc::Rc::new(move |(key, from), dropped, window, cx| {
                let (key, from) = (key.clone(), *from);
                let _ = moved.update(cx, |page, cx| page.dropped(key, from, dropped, window, cx));
            });
        let on_slot: calendar::OnSlot = std::rc::Rc::new(move |slot, bounds, window, cx| {
            let _ = me.update(cx, |page, cx| {
                page.new_at(slot, Spot::thing(bounds), window, cx)
            });
        });
        let slot_page = cx.entity().downgrade();
        let on_slot_menu: calendar::OnMenu = std::rc::Rc::new(move |slot, spot, _, cx| {
            let _ = slot_page.update(cx, |page, cx| match slot {
                Ok(slot) => page.slot_menu(slot, spot, cx),
                Err(e) => page.host.report(Status::failure(e), cx),
            });
        });
        let day_page = cx.entity().downgrade();
        let on_day_menu: calendar::OnMenu = std::rc::Rc::new(move |day, spot, _, cx| {
            let _ = day_page.update(cx, |page, cx| match day {
                Ok(day) => page.day_menu(day, spot, cx),
                Err(e) => page.host.report(Status::failure(e), cx),
            });
        });
        let week = self.calendar.days(
            t,
            Frame {
                id: "operations-week".into(),
                days,
                now: Timestamp::now(),
                items,
                bands,
                on_slot: Some(on_slot),
                on_slot_menu: Some(on_slot_menu),
                on_day_menu: Some(on_day_menu),
                on_move: Some(on_move),
                step: STEP,
            },
        );
        div()
            .debug_selector(|| "operations-calendar".into())
            .size_full()
            .child(week)
            .into_any_element()
    }

    /// One time on the week: its kind's mark and name, and its time where
    /// there is room; filled in its state's colour once it has happened,
    /// outlined while it is coming, ringed in the accent when chosen.
    fn occurrence(
        &self,
        t: &Theme,
        ops: &Ops,
        o: &Occurrence,
        height: f32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let op = ops.operation(&o.key);
        let name = op.map_or_else(|| o.key.id.clone(), |op| op.name.clone());
        let colour = state_colour(t, o.state);
        let coming = matches!(o.state, State::Coming | State::Paused | State::Unsent);
        let at = o.start.to_zoned(local()).strftime("%H:%M").to_string();
        let key = o.key.clone();
        let tip = format!("{name}\n{at} · {}", o.words);
        let second = o.start.as_second();
        let id = format!("occurrence-{}-{}-{second}", o.key.node, o.key.id);
        let focus = self.time_focus(&id, cx);
        div()
            .id(SharedString::from(id))
            .track_focus(&focus)
            .relative()
            .child(pane::follow_focus(
                self.calendar.scrolled(),
                &focus,
                &self.follow,
            ))
            .debug_selector({
                let s = format!("occurrence-{}-{}", o.key.id, state_word(o.state));
                move || s
            })
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .px(px(size::HEAD_GAP))
            .rounded(px(size::RADIUS))
            .border_1()
            .map(|d| {
                if coming {
                    d.border_color(alpha(colour, COMING_EDGE)).bg(t.bg)
                } else {
                    d.border_color(alpha(colour, PAST_FILL))
                        .bg(alpha(colour, PAST_FILL))
                }
            })
            // Nothing went at this time.
            .when(o.state == State::Unsent, |d| d.border_dashed())
            // Where the answer pointed at in a move's question would put
            // it: outlined in dashes, until the answer is made.
            // Its day and time, named for tests: where it is drawn.
            .child(div().debug_selector({
                let s = format!(
                    "at-{}-{}",
                    o.key.id,
                    o.start.to_zoned(local()).strftime("%Y-%m-%dT%H:%M")
                );
                move || s
            }))
            .when(self.proposed(o), |d| {
                let s = format!("proposed-{}", o.key.id);
                d.border_dashed()
                    .border_color(t.accent)
                    .child(div().debug_selector(move || s))
            })
            .cursor_pointer()
            .tab_index(0)
            .focus(|s| s.border_color(t.accent))
            .text_size(px(size::SMALL))
            .tooltip(kit::tip(tip))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(size::HEAD_GAP))
                    .whitespace_nowrap()
                    .child(kind_mark(t, o.key.kind, colour, !coming))
                    .when(o.state == State::Paused, |d| {
                        d.child(pause_mark(t, &o.key.id))
                    })
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_color(if o.state == State::Paused {
                                t.dim
                            } else {
                                t.text
                            })
                            .child(name),
                    )
                    .when(!o.note.is_empty(), |d| {
                        let s = format!("note-{}-{}", o.key.id, o.note);
                        d.child(
                            div()
                                .debug_selector(move || s)
                                .flex_none()
                                .text_color(t.text2)
                                .child(o.note),
                        )
                    }),
            )
            .when(height >= TWO_LINES, |d| {
                d.child(div().text_color(t.text2).whitespace_nowrap().child(at))
            })
            .on_popup(
                MouseButton::Right,
                self.opens_menu(key.clone(), Some(Pressed::At(o.start)), cx),
            )
            .on_popup_click(self.opens_card(key, Some(Pressed::At(o.start)), cx))
    }

    /// The keyboard of one time, by its element's id.
    fn time_focus(&self, id: &str, cx: &App) -> FocusHandle {
        (self.each_time.borrow_mut().entry(id.to_string()))
            .or_insert_with(|| cx.focus_handle().tab_index(0).tab_stop(true))
            .clone()
    }

    /// The agenda: the week's days one under another, each its times in
    /// order, the frequent ones a line a day.
    fn agenda(
        &self,
        t: &Theme,
        ops: &Ops,
        shown: &BTreeSet<OperationKey>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let days = self.days();
        let now = Timestamp::now();
        let today = now.to_zoned(local()).date();
        // Today's day at the top as the agenda opens; another week from
        // its first day. It is held there while the week's reads land, as
        // the days above it fill, until the user turns the wheel. The
        // scroll places a day by where it stands itself, which it knows
        // once it has been drawn: drawn the first time, it is asked on the
        // frame after.
        if self.agenda_to_today.get() {
            if self.agenda.bounds().size.height > px(0.) {
                self.agenda_to_today.set(self.readings.reading());
                self.agenda
                    .scroll_to_top_of_item(days.day_of(now).unwrap_or(0));
            } else {
                let me = cx.entity().downgrade();
                cx.defer(move |cx| {
                    let _ = me.update(cx, |_, cx| cx.notify());
                });
            }
        }
        // A day with nothing to show is empty only as far as what is shown
        // was read.
        let read = |c| (self.kinds.iter()).any(|k| self.readings.coverage(*k) == c);
        let whole = !read(Coverage::Partial) && !read(Coverage::Unread) && !read(Coverage::Listed);
        let nothing = match whole {
            true => "Nothing",
            false if read(Coverage::Unread) => "Nothing read yet",
            false => "Nothing that could be read",
        };
        let mut list: Vec<AnyElement> = vec![];
        for day in 0..days.count {
            let date = days.date(day);
            let (from, until) = (days.start_of(day), days.start_of(day + 1));
            let mut rows: Vec<AnyElement> = vec![];
            for band in ops.bands_on(from).filter(|b| shown.contains(&b.key)) {
                let key = &band.key;
                let k = key.clone();
                let id = format!("band-row-{}-{}-{day}", key.node, key.id);
                let focus = self.time_focus(&id, cx);
                rows.push(
                    agenda_row(
                        t,
                        id,
                        "All day".into(),
                        key.kind,
                        if band.failed > 0 {
                            State::Failed
                        } else if band.done > 0 {
                            State::Done
                        } else if !band.unsent.is_empty() {
                            State::Unsent
                        } else {
                            State::Coming
                        },
                        band.name.clone(),
                        band.words.clone(),
                    )
                    .track_focus(&focus)
                    .child(pane::follow_focus(&self.agenda, &focus, &self.follow))
                    .on_popup(
                        MouseButton::Right,
                        self.opens_menu(k.clone(), Some(Pressed::Day(band.from)), cx),
                    )
                    .on_popup_click(self.opens_card(k, Some(Pressed::Day(band.from)), cx))
                    .into_any_element(),
                );
            }
            for o in ops.occurrences.iter().filter(|o| {
                shown.contains(&o.key) && ops.marked(o) && o.start >= from && o.start < until
            }) {
                let name = ops
                    .operation(&o.key)
                    .map_or_else(|| o.key.id.clone(), |op| op.name.clone());
                let k = o.key.clone();
                let mut when = o.start.to_zoned(local()).strftime("%H:%M").to_string();
                if o.end > o.start + SignedDuration::from_mins(1) {
                    when = format!("{when} – {}", o.end.to_zoned(local()).strftime("%H:%M"));
                }
                let id = format!("agenda-{}-{}-{}", o.key.node, o.key.id, o.start.as_second());
                let focus = self.time_focus(&id, cx);
                rows.push(
                    agenda_row(t, id, when, o.key.kind, o.state, name, o.words.clone())
                        .track_focus(&focus)
                        .child(pane::follow_focus(&self.agenda, &focus, &self.follow))
                        .on_popup(
                            MouseButton::Right,
                            self.opens_menu(k.clone(), Some(Pressed::At(o.start)), cx),
                        )
                        .on_popup_click(self.opens_card(k, Some(Pressed::At(o.start)), cx))
                        .into_any_element(),
                );
            }
            let is_today = date == today;
            let head = div()
                .flex()
                .items_baseline()
                .gap(px(size::HEAD_GAP))
                .pb(px(size::LABEL_BOTTOM))
                .border_b_1()
                .border_color(t.divider)
                .child(
                    div()
                        .font_weight(if is_today {
                            FontWeight::BOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(if date < today { t.text2 } else { t.text })
                        .child(date.strftime("%A %-d %B").to_string()),
                )
                .when(is_today, |d| {
                    d.child(div().text_color(t.text2).child("Today"))
                });
            let body = if rows.is_empty() {
                div()
                    .py(px(size::LABEL_BOTTOM))
                    .text_color(t.dim)
                    .debug_selector(move || format!("agenda-empty-whole-{whole}"))
                    .child(nothing)
            } else {
                div().flex().flex_col().children(rows)
            };
            list.push(
                div()
                    .debug_selector(move || format!("agenda-day-{date}"))
                    .max_w(px(size::MEASURE))
                    .flex()
                    .flex_col()
                    .child(head)
                    .child(body)
                    .into_any_element(),
            );
        }
        // The days are the scroll's own children, so one is brought to
        // its top by its place.
        pane::scroll("operations-agenda-list")
            .debug_selector(|| "operations-agenda-list".into())
            .track_scroll(&self.agenda)
            .on_scroll(cx.listener(|page, _, _, _| page.agenda_to_today.set(false)))
            .size_full()
            .p(px(size::PAD))
            .gap(px(size::SECTION_GAP))
            .children(list)
            .into_any_element()
    }
}

/// A line of the agenda: when, the kind's mark in the state's colour, the
/// name and what happened.
#[allow(clippy::too_many_arguments)]
fn agenda_row(
    t: &Theme,
    id: String,
    when: String,
    kind: Kind,
    state: State,
    name: String,
    words: String,
) -> Stateful<Div> {
    let colour = state_colour(t, state);
    let coming = matches!(state, State::Coming | State::Paused | State::Unsent);
    let selector = format!("agenda-{name}");
    let accent = t.accent;
    pane::row(t, SharedString::from(id), false)
        .debug_selector(move || selector)
        .relative()
        .border_1()
        .border_color(gpui::transparent_black())
        .tab_index(0)
        .focus(move |s| s.border_color(accent))
        .flex()
        .items_center()
        .gap(px(size::HEAD_GAP))
        .child(
            div()
                .w(px(AGENDA_TIME_W))
                .flex_none()
                .text_color(t.text2)
                .child(when),
        )
        .child(kind_mark(t, kind, colour, !coming))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(name),
        )
        .child(
            div()
                .flex_none()
                .text_color(if state == State::Failed {
                    t.error
                } else {
                    t.text2
                })
                .child(words),
        )
}

/// A band's counts after its name, "288 done · 2 failed", the failures
/// in the error colour; nothing on a day with none yet.
fn band_counts(t: &Theme, band: &Band) -> Div {
    let selector = format!(
        "band-counts-{}-{}-done-{}-failed",
        band.key.id, band.done, band.failed
    );
    div()
        .debug_selector(move || selector)
        .flex()
        .gap(px(size::HEAD_GAP))
        .when(band.done > 0, |d| {
            d.child(
                div()
                    .text_color(t.text2)
                    .child(format!("{} done", band.done)),
            )
        })
        .when(band.failed > 0, |d| {
            d.child(
                div()
                    .text_color(t.error)
                    .child(format!("{} failed", band.failed)),
            )
        })
        .when(!band.unsent.is_empty(), |d| {
            d.child(div().text_color(t.text2).child(band.unsent.clone()))
        })
}

/// A kind's mark: a prompt round, a timer square; filled in
/// `colour` once it has happened, its outline while it is coming.
pub(crate) fn kind_mark(t: &Theme, kind: Kind, colour: Hsla, filled: bool) -> Div {
    let _ = t;
    let mark = div().flex_none().border_1().border_color(colour);
    let mark = match kind {
        Kind::Prompt => mark.size(px(MARK)).rounded_full(),
        Kind::Timer => mark.size(px(MARK)),
    };
    if filled { mark.bg(colour) } else { mark }
}

/// A paused prompt's mark beside its kind's: two bars, told from a coming
/// send by shape, not by colour or dimness alone.
fn pause_mark(t: &Theme, id: &str) -> Div {
    let selector = format!("paused-mark-{id}");
    let bar = || div().w(px(PAUSE_BAR)).h(px(MARK)).bg(t.text2);
    div()
        .debug_selector(move || selector)
        .flex_none()
        .flex()
        .gap(px(PAUSE_BAR))
        .child(bar())
        .child(bar())
}

/// A state's colour: the five meanings the app gives colour, and quiet
/// for what has not happened yet.
pub(crate) fn state_colour(t: &Theme, state: State) -> Hsla {
    match state {
        State::Done => t.done,
        State::Failed => t.error,
        State::Running => t.running,
        State::NeedsUser => t.needs,
        State::Coming => t.text2,
        State::Paused => t.dim,
        State::Unsent => t.text2,
    }
}

/// A state in a word.
pub(crate) fn state_word(state: State) -> &'static str {
    match state {
        State::Done => "Done",
        State::Failed => "Failed",
        State::Running => "Running",
        State::NeedsUser => "Needs you",
        State::Coming => "Coming",
        State::Paused => "Paused",
        State::Unsent => "Not sent",
    }
}

/// Where a send was before the answer pointed at in a move's question
/// would move it: its outline in dashes, its name dim.
fn ghost(t: &Theme, ops: &Ops, o: &Occurrence) -> Div {
    let name = ops
        .operation(&o.key)
        .map_or_else(|| o.key.id.clone(), |op| op.name.clone());
    let s = format!(
        "ghost-{}-{}",
        o.key.id,
        o.start.to_zoned(local()).strftime("%Y-%m-%dT%H:%M")
    );
    div()
        .debug_selector(move || s)
        .size_full()
        .px(px(size::HEAD_GAP))
        .rounded(px(size::RADIUS))
        .border_1()
        .border_dashed()
        .border_color(t.dim)
        .overflow_hidden()
        .whitespace_nowrap()
        .text_ellipsis()
        .text_size(px(size::SMALL))
        .text_color(t.dim)
        .child(name)
}
