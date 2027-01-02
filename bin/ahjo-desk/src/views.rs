//! How the window is laid out: the list of asks at the left (put away
//! with Ctrl+B), the conversation beside it, and the surface (what the
//! agent published, where he marks) taking the rest; each edge between
//! them dragged where he wants it, and kept. No bar runs over the three:
//! every row of the window is for the ask or his answer, and what is done
//! to the whole Desk sits behind one menu. The conversation is each round
//! as a turn of the agent's, his answer to it as his turn, their comments
//! between, and right under it his words, with his marks above them.
//! Options and the agent's recommendation stand in the agent's turn as an
//! aid: he can lean to one, but his words are the answer.

use crate::answer::Gist;
use crate::app::{DeskApp, Grip, Key, List, Reach, Reached};
use crate::icons::Icon;
use crate::marks;
use crate::menus::Target;
use crate::model::{self, Ask, Form, MediaKind};
use crate::moving::{Moment, fade};
use crate::panel::{BLOCK, LINE, readable};
use crate::tokens::{self, CAP_TEXT, GAP, GAP_SMALL, META};
use ahjo_app_kit::frame;
use ahjo_app_kit::panel::{Act, EdgeColumn, Section};
use ahjo_app_kit::popup::{self, OpensPopup, OpensPopupOnClick};
use ahjo_app_kit::theme::{FAMILY, Theme, alpha, rgb, theme, ty};
use ahjo_app_kit::widgets::kit::{self, GripEdge, Kind, Phase};
use ahjo_app_kit::widgets::pane;
use ahjo_app_kit::widgets::select::{self, Selectable};
use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, Hsla, IntoElement, MouseButton, ObjectFit,
    Render, SharedString, Stateful, StyledImage, Window, canvas, div, img, prelude::*, px,
    relative,
};
use std::rc::Rc;

impl Render for DeskApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.take_aim(window, cx);
        self.keep_drafts(cx);
        self.wear_world(cx);
        let t = theme(cx).clone();
        let moment = self.moment(window, cx);
        let moment = moment.as_ref();
        // The columns share what the rail leaves.
        let wide = f32::from(window.viewport_size().width) - tokens::RAIL;
        let (_, talk_w) = self.columns(wide);
        let (_, lines) = self.answer_split(window, &t);
        // Under a question they scroll with it, so all of them show.
        let lines = if self.draft().at.is_some() {
            usize::MAX
        } else {
            lines
        };
        self.words.update(cx, |f, _| f.set_max_lines(lines));
        let shown = self.current_ask().cloned();
        let looked = shown.is_some() && !self.items().is_empty();
        {
            let painted = (self.current.as_ref()).filter(|_| !looked).map(|key| key.0);
            let mut places = self.places.borrow_mut();
            (places.front, places.painted) = (self.current.clone(), painted);
        }
        let settings = self.settings_open(cx);
        let full = self.full && looked && !settings;
        let body = if settings {
            // Settings stand over the window: nothing of the surface is
            // drawn under them, as a page shown inside it would show
            // through.
            div().size_full().into_any_element()
        } else if self.on().next().is_none() {
            // A desk waits for the word on its project before it shows.
            let is_reading = !self.desks.is_empty() && !self.statuses_known();
            let said = match is_reading {
                true => pane::vacant(&t, READING_DESKS, None).into_any_element(),
                false => no_desks(&t),
            };
            with_notices(self.notices(cx), said)
        } else if full {
            let stage = self.stage(None, window, cx);
            div()
                .size_full()
                .on_drop(cx.listener(|app, paths: &gpui::ExternalPaths, _, cx| {
                    app.drop_files(paths.paths(), cx)
                }))
                .relative()
                .child(with_notices(self.notices(cx), stage))
                .children(self.said_over(&t, tokens::TOOLS, cx))
                .into_any_element()
        } else {
            let main = match shown {
                // Nothing waiting on desks of one world: the room of an
                // ask with nothing to look at, in that world, its name at
                // the head and its painting at rest where the pictures go.
                None => match self.one_world().and_then(|d| self.world(d)).cloned() {
                    Some(world) => {
                        let list_w = self.columns(wide).0;
                        let stage_w = wide - list_w - talk_w - 1.;
                        let clear = self.arriving_clear(moment, self.all_clear(&t, false, cx));
                        let notices = self.notices(cx);
                        let edge = self.talk_edge(&t, talk_w, wide, window, cx);
                        let rest = self.at_rest(&t, stage_w, self.one_world(), cx);
                        div()
                            .size_full()
                            .flex()
                            .child(
                                div()
                                    .debug_selector(|| "answer-column".into())
                                    .w(px(talk_w))
                                    .flex_none()
                                    .h_full()
                                    .flex()
                                    .flex_col()
                                    .bg(t.surface)
                                    .child(self.headed(&t, band(&t, &world), cx))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_h_0()
                                            .child(with_notices(notices, clear)),
                                    ),
                            )
                            .child(edge)
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .h_full()
                                    .relative()
                                    .child(self.arriving(moment, rest))
                                    .children(self.old_pictures(moment)),
                            )
                            .into_any_element()
                    }
                    None => {
                        let clear = self.arriving_clear(moment, self.all_clear(&t, true, cx));
                        let clear = self.headed(&t, div().size_full().child(clear), cx);
                        with_notices(self.notices(cx), clear.into_any_element())
                    }
                },
                // The answer and the reply stand where they stand for
                // every ask (AH58): one with nothing to look at shows its
                // world's painting where the pictures go.
                Some(ask) => {
                    let list_w = self.columns(wide).0;
                    let stage_w = wide - list_w - talk_w - 1.;
                    div()
                        .on_drop(cx.listener(|app, paths: &gpui::ExternalPaths, _, cx| {
                            app.drop_files(paths.paths(), cx)
                        }))
                        .size_full()
                        .flex()
                        .child(
                            div()
                                .debug_selector(|| "answer-column".into())
                                .w(px(talk_w))
                                .flex_none()
                                .h_full()
                                .child(self.conversation(&t, &ask, moment, window, cx)),
                        )
                        .child(self.talk_edge(&t, talk_w, wide, window, cx))
                        .child({
                            let pictures = if looked {
                                self.stage(moment, window, cx)
                            } else {
                                let d = self.current.as_ref().map(|k| k.0);
                                let rest = self.at_rest(&t, stage_w, d, cx);
                                self.arriving(moment, rest).into_any_element()
                            };
                            div()
                                .flex_1()
                                .min_w_0()
                                .h_full()
                                .relative()
                                .child(pictures)
                                .children(self.old_pictures(moment))
                        })
                        .into_any_element()
                }
            };
            div()
                .size_full()
                .flex()
                .child(self.rail(&t, cx))
                .children(self.list_column(&t, wide, moment, window, cx))
                .child(div().flex_1().min_w_0().h_full().child(main))
                .children(self.thrown_card(&t, moment, window, cx))
                .into_any_element()
        };
        let frame = self.frame.clone();
        div()
            .id("desk")
            .track_focus(&self.focus)
            // The frame's keys first: the open menu's, and Escape closing
            // what stands on top, wherever the keyboard is.
            .capture_key_down(cx.listener(|app, e, window, cx| {
                if frame::key(&app.frame, e, window, cx) {
                    cx.stop_propagation();
                }
            }))
            .capture_key_up(cx.listener(|app, _, _, _| app.let_key_go()))
            .on_key_down(cx.listener(|app, e, window, cx| app.on_key(e, window, cx)))
            .size_full()
            .bg(t.bg)
            .text_color(t.text)
            .font_family(FAMILY)
            .text_size(px(META))
            .relative()
            .child(body)
            .children(frame::over_window(&frame, window, cx))
            // Ctrl+wheel a picture did not take sizes the whole app.
            .child(ahjo_app_kit::zoom::app_catch(self.app_wheel_handle(), {
                let me = cx.entity().downgrade();
                move |n, window, cx| {
                    let _ = me.update(cx, |app, cx| {
                        use ahjo_app_kit::zoom::Zoom;
                        let z = if n > 0 { Zoom::In } else { Zoom::Out };
                        app.zoom_app(z, n.abs(), window, cx)
                    });
                }
            }))
    }
}

impl DeskApp {
    // ---- The menu, the column edges ----

    /// The button that opens the settings menu where it is. A desk that
    /// is not running while another answers is a small dot on it, named
    /// in its tip and in the menu, not an error.
    fn menu_button(&self, t: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let away: Vec<String> = self
            .on()
            .filter(|(_, d)| matches!(d.reach, Reach::Away(_)))
            .map(|(_, d)| format!("{}: {}", d.name(), d.state()))
            .collect();
        let tip = match away.as_slice() {
            [] => "Desks, order and settings".to_string(),
            away => format!("Desks, order and settings · {}", away.join(", ")),
        };
        let open = self.menu_open(cx);
        icon_button(t, "menu-open", Icon::Settings, open)
            .debug_selector(|| "menu-open".into())
            .relative()
            .child(ahjo_app_kit::pointer::watch())
            .when(!away.is_empty() && !open, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(3.))
                        .right(px(3.))
                        .size(px(tokens::DOT))
                        .rounded_full()
                        .bg(t.dim),
                )
            })
            // Not over the menu it opened.
            .when(!open, |d| d.tooltip(kit::tip(tip)))
            .on_popup_click(popup::to_page(
                cx.entity().downgrade(),
                |app, spot, _, cx| app.open_menu(spot, cx),
            ))
    }

    /// Update, when the node it was installed from hands out another
    /// build: quiet words in the action colour, at the list's foot, or
    /// beside the menu with the list away.
    fn update_button(&self, t: &Theme, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        use ahjo_app_kit::update::Tone;
        let badge = self.updates.read(cx).badge()?;
        let updates = self.updates.clone();
        Some(
            button(t, "update", badge.words, Kind::Quiet)
                .flex_none()
                .text_color(match badge.tone {
                    Tone::Action => t.accent,
                    Tone::Busy => t.dim,
                    Tone::Failed => t.error,
                })
                .tooltip(kit::tip(badge.tip))
                .when(badge.acts, |b| {
                    b.on_click(move |_, window, cx| updates.update(cx, |u, cx| u.act(window, cx)))
                }),
        )
    }

    /// The button that puts the list away or brings it back.
    fn list_button(&self, t: &Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let open = !self.config.fold_list;
        icon_button(t, "list-toggle", Icon::Sidebar, open)
            .debug_selector(|| "list-toggle".into())
            .tooltip(kit::tip(if open {
                "Put the list away · Ctrl+B"
            } else {
                "Show the list · Ctrl+B"
            }))
            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.toggle_fold(cx)))
    }

    /// The edge between the answer and the surface: a line whose kit grip
    /// drags the answer wider or narrower; a double click puts it back.
    fn talk_edge(
        &self,
        t: &Theme,
        talk_w: f32,
        wide: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let me = cx.entity().downgrade();
        let grip = kit::grip(
            t,
            "grip-talk",
            GripEdge::Right,
            talk_w,
            self.column_range(Grip::Talk, wide),
            window,
            cx,
            move |width, phase, _, cx| {
                let _ = me.update(cx, |app, cx| match phase {
                    Phase::Moving => app.size_column(Grip::Talk, Some(width), false, cx),
                    Phase::Kept => app.size_column(Grip::Talk, Some(width), true, cx),
                    Phase::Reset => app.size_column(Grip::Talk, None, true, cx),
                });
            },
        );
        div()
            .w(px(1.))
            .h_full()
            .flex_none()
            .bg(t.divider)
            .relative()
            .child(grip)
    }

    /// The list of asks at the window's left, as the kit draws a column at
    /// the window's edge: its head (what waits, what he answered, the
    /// menu) and Close, which puts it away (Ctrl+B); dragged by its edge;
    /// sliding as it goes and comes back.
    fn list_column(
        &mut self,
        t: &Theme,
        wide: f32,
        moment: Option<&Moment>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let open = !self.config.fold_list;
        let share = self.list_slide.share(open, window)?;
        let width = tokens::columns(wide, true, self.config.list_w, self.config.talk_w).0;
        let range = self.column_range(Grip::List, wide);
        let first = tokens::columns(wide, true, None, self.config.talk_w).0;
        let (folds, sized) = (cx.entity().downgrade(), cx.entity().downgrade());
        let let_go = cx.entity().downgrade();
        let close: Act = Rc::new(move |_, cx| {
            let _ = folds.update(cx, |app, cx| app.toggle_fold(cx));
        });
        let list = Section {
            id: "list",
            tabs: None,
            head: self.lists(t, cx).into_any_element(),
            content: self.side_panel(t, width, moment, window, cx),
            back: None,
            close: Some((close.clone(), "Esc, Ctrl+B")),
        };
        let column = EdgeColumn {
            id: "list",
            left: true,
            width,
            range,
            first_width: first,
            body: vec![(list.render(t).into_any_element(), None)],
            close_shown: None,
            focus: self.list_focus.clone(),
            close,
            // Escape lets go of Find first, then puts the list away.
            escape: Some(Rc::new(move |_, cx| {
                let _ = let_go.update(cx, |app, cx| {
                    if app.list == List::Answered && !app.find_words.is_empty() {
                        app.find.update(cx, |f, cx| f.set("", false, cx));
                        app.find_words.clear();
                        cx.notify();
                    } else {
                        app.toggle_fold(cx);
                    }
                });
            })),
            sized: Rc::new(move |width, keep, _, cx| {
                let _ = sized.update(cx, |app, cx| {
                    // A double click puts it back at its share of the
                    // window, which follows the window as it is sized.
                    let width = (!keep || (width - first).abs() > 0.5).then_some(width);
                    app.size_column(Grip::List, width, keep, cx)
                });
            }),
        };
        Some(column.render(t, share, window, cx))
    }

    /// Nothing to answer: every desk read and none waiting, the desks
    /// still being reached, or none of them answering. A desk away while
    /// another answers is left to the settings button. Under the theme's
    /// `raven`, or the words alone beside a world's painting.
    fn all_clear(&self, t: &Theme, raven: bool, cx: &mut Context<Self>) -> AnyElement {
        let vacant = if raven { pane::vacant } else { pane::empty };
        let none_answer = self.reached() == Reached::None;
        let failed: Vec<String> = self
            .on()
            .filter_map(|(_, d)| match &d.reach {
                Reach::Failed(e) => Some(format!("{}: {}", d.name(), e.message)),
                Reach::Away(e) if none_answer => Some(format!("{}: {}", d.name(), e.message)),
                _ => None,
            })
            .collect();
        let trouble = failed.into_iter().enumerate().map(|(i, f)| {
            div()
                .text_color(t.error)
                .child(ahjo_app_kit::widgets::select::label(("desk-failed", i), f))
                .into_any_element()
        });
        let lines = |d: Div| {
            d.flex()
                .flex_col()
                .items_center()
                .gap(px(GAP_SMALL))
                .text_center()
        };
        let body = match self.reached() {
            Reached::Some => vacant(
                t,
                "All clear. Nobody is waiting on you; a new ask shows here as an agent posts it.",
                Some(lines(div()).children(trouble).into_any_element()),
            )
            .into_any_element(),
            Reached::Waiting => vacant(t, READING_DESKS, None).into_any_element(),
            Reached::None => vacant(
                t,
                "No desk is answering. The Desk reads each one again when it comes back.",
                Some(
                    lines(div())
                        .children(trouble)
                        .child(div().pt(px(GAP_SMALL)).child(
                            button(t, "try-again", "Try again", Kind::Primary).on_click(
                                cx.listener(|app, _: &ClickEvent, _, cx| app.refresh_all(cx)),
                            ),
                        ))
                        .into_any_element(),
                ),
            )
            .into_any_element(),
        };
        // With the list away, Update stands at the top.
        div()
            .size_full()
            .relative()
            .child(body)
            .when(self.config.fold_list, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(px(GAP_SMALL))
                        .left(px(GAP_SMALL))
                        .flex()
                        .gap(px(2.))
                        .children(self.update_button(t, cx)),
                )
            })
            .into_any_element()
    }

    // ---- The list of asks ----

    /// The list at the window's left, as the web desk has it: each ask by
    /// its kind, its title in words to read, where it comes from and how
    /// long it has waited, its picture beside. Put away with Ctrl+B.
    fn side_panel(
        &mut self,
        t: &Theme,
        width: f32,
        moment: Option<&Moment>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let queue = self.rows();
        let answered_list = self.list == List::Answered;
        let by_project = !answered_list && self.config.order == crate::desk::Order::ByProject;
        // Each desk's theme, made once for all its rows.
        let themes: Vec<Theme> = (0..self.desks.len()).map(|d| self.theme_of(d, t)).collect();
        let mut rows: Vec<AnyElement> = Vec::new();
        // What he answered goes under the day it left Waiting (AH124).
        let now = time::OffsetDateTime::now_utc();
        let mut day_was = None;
        for (i, k) in queue.iter().enumerate() {
            let Some(ask) = self.ask(k).cloned() else {
                continue;
            };
            if by_project && (i == 0 || queue[i - 1].0 != k.0) {
                rows.push(self.group_head(t, k.0, i == 0, cx).into_any_element());
            }
            if answered_list {
                let day = day_heading(ask.left_at(), now);
                if day_was.as_ref() != Some(&day) {
                    rows.push(
                        div()
                            .id(gpui::ElementId::Name(format!("day-{day}").into()))
                            .flex_none()
                            .when(day_was.is_some(), |d| d.pt(px(GAP)))
                            .px(px(GAP_SMALL))
                            .child(ahjo_app_kit::widgets::kit::group_label(t, day.clone()))
                            .into_any_element(),
                    );
                    day_was = Some(day);
                }
            }
            // Its mark stands alone while it goes from row to row, and the
            // row lights as it comes.
            let on = match moment.filter(|_| self.mark_travels(moment)) {
                _ if self.current.as_ref() != Some(k) => 0.,
                Some(m) => m.list.clamp(0., 0.999),
                None => 1.,
            };
            let words = DeskApp::row_words(moment, k);
            let row = self.ask_row(t, &themes[k.0], k, &ask, (width, on, words), cx);
            let (key, right) = (k.clone(), Target::Ask(k.clone()));
            let row = div().flex_none().child(
                // Known by its ask, not its place: asks arrive and leave
                // while a click is pressed.
                row.id(gpui::ElementId::Name(
                    format!("ask-row-{}-{}", key.0, key.1).into(),
                ))
                .cursor_pointer()
                .on_popup(MouseButton::Right, DeskApp::on_right(right, cx))
                .on_click(
                    cx.listener(move |app, _: &ClickEvent, _, cx| app.open(Some(key.clone()), cx)),
                ),
            );
            rows.push(self.carried_row(moment, k, row).into_any_element());
        }
        // Desks of one home are away together: one line says it for them all.
        let mut failed: Vec<(String, String)> = Vec::new();
        for (_, d) in self.on() {
            let why = match &d.reach {
                Reach::Failed(e) => e.message.clone(),
                Reach::Away(_) if !d.asks.is_empty() => {
                    format!("{}: this is as last read", d.state())
                }
                _ => continue,
            };
            match failed.iter_mut().find(|(_, said)| *said == why) {
                Some((names, _)) => *names = format!("{names}, {}", d.name()),
                None => failed.push((d.name(), why)),
            }
        }
        div()
            .id("list-asks")
            .size_full()
            .flex()
            .flex_col()
            // Find stays over the list as it scrolls.
            .when(answered_list, |d| {
                d.child(
                    div()
                        .id("find-answered")
                        .debug_selector(|| "find-answered".into())
                        .flex_none()
                        .px(px(tokens::LIST_PAD))
                        .pt(px(tokens::LIST_PAD))
                        .child(self.find.clone()),
                )
            })
            .child(
                div().flex_1().min_h(px(tokens::WAITING_MIN)).flex().child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .relative()
                        .flex()
                        .flex_col()
                        .child(self.rows_gone(moment, &queue, &|d| {
                            self.world(d).map(|_| themes[d].surface)
                        }))
                        .child(
                            pane::scroll("rail")
                                .debug_selector(|| "list-rows".into())
                                .track_scroll(&self.rail)
                                .flex_1()
                                .p(px(tokens::LIST_PAD))
                                .gap(px(tokens::LIST_PAD / 2.))
                                .children(rows)
                                .when(queue.is_empty(), |d| {
                                    d.child(div().p(px(GAP)).text_color(t.dim).child(
                                        if answered_list && !self.find_words.trim().is_empty() {
                                            "Nothing you decided holds those words."
                                        } else if answered_list {
                                            "Nothing answered here yet."
                                        } else {
                                            "Nothing waiting."
                                        },
                                    ))
                                }),
                        )
                        .children(self.mark_travelling(moment, t.accent))
                        .children(fades(&self.rail, t.surface)),
                ),
            )
            .children(self.stored_group(t, width, window, cx))
            // What he answered last, under what waits.
            .children(
                (!answered_list)
                    .then(|| self.latest_card(t, true, window, cx))
                    .flatten()
                    .map(|card| {
                        div()
                            .flex_none()
                            .px(px(tokens::LIST_PAD))
                            .pb(px(tokens::LIST_PAD))
                            .child(self.resting_card(moment, card))
                    }),
            )
            // A desk that does not answer says so where its asks would be.
            .children((!failed.is_empty()).then(|| {
                div()
                    .flex_none()
                    .p(px(GAP))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .border_t_1()
                    .border_color(t.divider)
                    .text_size(px(CAP_TEXT))
                    .children(failed.into_iter().enumerate().map(|(i, (name, e))| {
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_color(t.error).child(name))
                            .child(
                                div().line_clamp(2).text_color(t.text2).child(
                                    ahjo_app_kit::widgets::select::label(("failed-why", i), e),
                                ),
                            )
                    }))
            }))
            // The list's head has no room to spare at its narrowest.
            .children(self.update_button(t, cx).map(|b| {
                div()
                    .flex_none()
                    .px(px(GAP_SMALL))
                    .py(px(4.))
                    .flex()
                    .border_t_1()
                    .border_color(t.divider)
                    .child(b)
            }))
            .into_any_element()
    }

    /// The row of `ask`, `k`, in its desk's theme `rt`: in a list `width`
    /// wide, lit as far as it is `on`, the one in front, this much of its
    /// `words` showing.
    pub(crate) fn ask_row(
        &mut self,
        t: &Theme,
        rt: &Theme,
        k: &Key,
        ask: &Ask,
        (width, lit, words): (f32, f32, f32),
        cx: &mut Context<Self>,
    ) -> Div {
        let on = lit == 1.;
        let many = self.many_desks();
        let answered_list = self.list == List::Answered;
        let world = self.world(k.0).cloned();
        let first = ask
            .all_media()
            .into_iter()
            .find(|m| m.kind() == MediaKind::Image)
            .cloned();
        // Answered asks are many and looked at seldom: their pictures
        // are fetched when one is opened, not for the list.
        let first = first.filter(|_| !answered_list);
        let thumb = first.and_then(|m| match self.picture(k.0, ask, &m, cx) {
            Some(crate::app::Pic::Ready { image, w, h, .. }) => {
                Some((image.clone(), tokens::thumb_fit(*w, *h)))
            }
            _ => None,
        });
        // The desk's name only tells one desk's asks from another's,
        // and a world tells it without words.
        let mut meta = if many && world.is_none() {
            vec![format!("{} {}", self.desks[k.0].name(), ask.id)]
        } else {
            vec![ask.id.clone()]
        };
        // Agents often title a later round with it already.
        let round = format!("round {}", ask.round());
        if ask.round() > 1 && !ask.title.to_lowercase().contains(&round) {
            meta.push(round);
        }
        // How many options or questions says what kind of ask it is.
        match ask.form() {
            // "Answered 2 of 2" says it once answered.
            Form::Grill if !(answered_list && ask.answer.is_some()) => {
                meta.push(counted(ask.questions.len(), "question"))
            }
            Form::Open if !ask.options.is_empty() => {
                meta.push(counted(ask.options.len(), "option"))
            }
            Form::Hands => meta.push("by hand".into()),
            _ if ask.follows.is_some() => {
                meta.extend(ask.follows.iter().map(|f| format!("follows {f}")))
            }
            _ => {}
        }
        let all = ask.all_media();
        if ask.doc.is_some() || all.iter().any(|m| m.kind() == MediaKind::Text) {
            meta.push("document".into());
        }
        if all.iter().any(|m| m.kind() == MediaKind::Page) {
            meta.push("page".into());
        }
        if all
            .iter()
            .any(|m| matches!(m.kind(), MediaKind::Video | MediaKind::OtherVideo))
        {
            meta.push("clip".into());
        }
        // What he has said on it: the options he chose, his words in
        // quotes. His marks are
        // counted in words; their numbered pins belong on the picture,
        // where they point at something (AH14: no little circles).
        let (gist, when) = match &ask.answer {
            Some(a) if answered_list => {
                if a.verdict != "pick" && a.verdict != "marks" {
                    meta.push(verdict_words(a, ask));
                } else if let Some(via) = &a.via {
                    meta.push(format!("on {via}"));
                }
                (Gist::of_answer(a, ask), short_age(&a.at))
            }
            _ if answered_list => (Gist::default(), short_age(ask.left_at())),
            _ => {
                let at = (self.desks[k.0].place.url.clone(), k.1.clone(), ask.round());
                let gist = self
                    .drafts
                    .get(&at)
                    .map(|d| Gist::of_draft(d, ask))
                    .or_else(|| Some(self.stored(k)?.gist(ask)))
                    .unwrap_or_default();
                (gist, short_age(&ask.created_at))
            }
        };
        match gist.marks {
            0 => {}
            1 => meta.push("1 mark".into()),
            n => meta.push(format!("{n} marks")),
        }
        if answered_list {
            meta.extend(ask.taken_off().map(str::to_lowercase));
            meta.extend(self.untold(k.0, ask).map(|_| "agent not told yet".into()));
        }
        meta.push(when);
        let thumb = thumb.filter(|_| width >= tokens::LIST_THUMBS);
        // How long it has waited is never cut: the rest gives way.
        let when = meta.pop().unwrap_or_default();
        let row_painting = world
            .as_ref()
            .and_then(|w| w.row_painting(&ask.id))
            .cloned();
        crate::panel::lifted(rt, on)
            // Its painting is clipped to it, and a clipped row
            // would give way to the others' height.
            .flex_none()
            .relative()
            .overflow_hidden()
            .min_h(px(tokens::ROW_MIN))
            .flex()
            .gap(px(GAP))
            .px(px(GAP))
            .py(px(GAP - 2.))
            .text_color(rt.text)
            // A row in a world stands in its ground, the slice of
            // its painting that is this ask's behind it, the words'
            // side veiled; the one in front shows more of it.
            .when_some(world.as_ref(), |d, _| {
                d.bg(rt.surface)
                    .when(!on, |d| d.hover(|d| d.border_color(rt.dim)))
                    .children(row_painting.as_ref().map(|p| {
                        painting(
                            p,
                            tokens::ROW_PAINTING
                                + (tokens::ROW_PAINTING_ON - tokens::ROW_PAINTING) * lit,
                        )
                    }))
                    .children(veil(rt.surface, 90., tokens::ROW_VEIL, tokens::ROW_VEIL_AT))
            })
            .when(!on && world.is_none(), |d| {
                let ground = rt.accent_light();
                d.border_color(gpui::transparent_black())
                    .bg(alpha(ground, ground.a * lit))
                    .hover(|d| d.bg(t.accent_soft()))
            })
            // The title and what he said beside the picture, and
            // the quiet line across the row's foot, where it has
            // room enough not to be cut.
            .flex_col()
            .justify_between()
            .gap(px(GAP_SMALL))
            .child(
                div()
                    .opacity(words)
                    .flex()
                    .gap(px(GAP))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                // The list scans in one face,
                                // whatever the rows' worlds (AH58).
                                div()
                                    .line_clamp(3)
                                    .text_ellipsis()
                                    .font_family(FAMILY)
                                    .font_weight(FontWeight::BOLD)
                                    .text_size(px(tokens::ROW_TITLE))
                                    .line_height(relative(1.35))
                                    .child(ask.title.clone()),
                            )
                            .children(
                                (!gist.picks.is_empty() || !gist.words.is_empty())
                                    .then(|| said_line(rt, &gist)),
                            ),
                    )
                    .when_some(thumb, |d, (image, (w, h))| {
                        d.child(
                            div()
                                .flex_none()
                                .w(px(tokens::ROW_THUMB_W))
                                .h(px(tokens::ROW_THUMB_H))
                                .flex()
                                .items_center()
                                .justify_center()
                                .rounded(px(tokens::RADIUS))
                                .overflow_hidden()
                                // The whole picture at its own
                                // shape, sized here: a portrait
                                // showed only its top half.
                                .child(img(image).w(px(w)).h(px(h)).object_fit(ObjectFit::Fill)),
                        )
                    }),
            )
            .child(meta_line(rt, ask.ending(), &meta, when).opacity(words))
            // Why the desk did not take his answer to it.
            .children(self.refusal(k.0, ask).map(|why| {
                div()
                    .debug_selector(|| "refused".into())
                    .opacity(words)
                    .text_size(px(CAP_TEXT))
                    .text_color(rt.error)
                    .child(why.to_string())
            }))
    }

    /// The rail at the window's left, there whether the list is out or
    /// away: at its top the list's way out and back, under it a tile for
    /// every desk (its painting and how many of its asks wait) and one for
    /// them all, when there are several; the menu at its foot. A tile
    /// shows that desk's asks alone; chosen again, every desk's.
    fn rail(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let tile = |id: gpui::ElementId, on: bool| {
            div()
                .id(id)
                .relative()
                .flex_none()
                .size(px(tokens::TILE))
                .rounded(px(tokens::CARD_RADIUS))
                .border_2()
                .border_color(if on {
                    t.accent
                } else {
                    gpui::transparent_black()
                })
                .cursor_pointer()
        };
        let inside = || {
            div()
                .size_full()
                .rounded(px(tokens::RADIUS))
                .overflow_hidden()
                .flex()
                .items_center()
                .justify_center()
        };
        let all = tile("rail-all".into(), self.only.is_none())
            .debug_selector(|| "rail-all".into())
            .child(
                inside()
                    .bg(t.raised)
                    .text_size(px(CAP_TEXT))
                    .text_color(t.text2)
                    .child("All"),
            )
            .tooltip(kit::tip("Every desk's asks"))
            .on_popup(
                MouseButton::Right,
                DeskApp::on_right(Target::Desk(None), cx),
            )
            .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.set_only(None, cx)));
        let tiles = self.on().enumerate().map(|(n, (d, desk))| {
            let name = desk.name();
            let waiting = self.waiting_on(d);
            let initial: String = name.chars().take(1).collect();
            let face = match &desk.world {
                Some(w) => match &w.paintings.tile {
                    Some(p) => {
                        inside().child(img(p.clone()).size_full().object_fit(ObjectFit::Cover))
                    }
                    None => {
                        let wt = w.theme(&self.base);
                        inside()
                            .bg(wt.surface)
                            .text_color(wt.text)
                            .font_family(wt.ty.display)
                            .child(initial)
                    }
                },
                None => inside().bg(t.raised).text_color(t.text2).child(initial),
            };
            let state = desk.state();
            let key = if n < 9 {
                format!(" · Ctrl+{}", n + 1)
            } else {
                String::new()
            };
            let tile = tile(("rail-desk", d).into(), self.only == Some(d))
                .debug_selector(move || format!("rail-desk-{d}"))
                .when(!matches!(desk.reach, Reach::Ok), |d| {
                    d.opacity(tokens::AWAY)
                })
                .child(face)
                .tooltip(kit::tip(format!("{name}: {state}{key}")))
                .on_popup(
                    MouseButton::Right,
                    DeskApp::on_right(Target::Desk(Some(d)), cx),
                )
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.set_only(Some(d), cx)));
            // The count stands over the tile, ring and all: inside it, the
            // chosen tile's ring was drawn across the number.
            div()
                .relative()
                .flex_none()
                .child(tile)
                .when(waiting > 0, |d| {
                    d.child(
                        div()
                            .absolute()
                            .right(px(-GAP_SMALL))
                            .bottom(px(-GAP_SMALL))
                            .child(waiting_count(t, waiting)),
                    )
                })
        });
        let tiles: Vec<_> = tiles.collect();
        let several = self.on().nth(1).is_some();
        div()
            .id("rail")
            .flex_none()
            .w(px(tokens::RAIL))
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .bg(t.bg)
            .relative()
            // Deeper than the list beside it, as the frame of the window.
            .child(layer().bg(alpha(gpui::black(), tokens::RAIL_SHADE)))
            .border_r_1()
            .border_color(t.divider)
            .child(
                div()
                    .relative()
                    .flex_none()
                    .w_full()
                    .h(px(tokens::TOOLS))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(self.list_button(t, cx)),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(GAP))
                    .pt(px(tokens::LIST_PAD + 2.))
                    .when(several, |d| d.child(all).children(tiles)),
            )
            .child(
                div()
                    .relative()
                    .flex_none()
                    .pb(px(GAP_SMALL))
                    .child(self.menu_button(t, cx)),
            )
            .into_any_element()
    }

    /// The head over a desk's asks when the list is by project: its
    /// painting, its name in its type, how many wait.
    fn group_head(
        &self,
        t: &Theme,
        d: usize,
        first: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let name = self.desks[d].name();
        let world = self.world(d);
        let gt = &self.theme_of(d, t);
        let waiting = self.waiting_on(d);
        div()
            .id(("group", d))
            .debug_selector(move || format!("group-{d}"))
            .relative()
            .overflow_hidden()
            .flex_none()
            .h(px(tokens::GROUP_HEAD))
            .when(!first, |h| h.mt(px(GAP_SMALL)))
            .rounded(px(tokens::CARD_RADIUS))
            .flex()
            .items_end()
            .gap(px(GAP_SMALL))
            .px(px(GAP))
            .pb(px(GAP_SMALL))
            .cursor_pointer()
            .bg(if world.is_some() {
                gt.surface
            } else {
                t.raised
            })
            .children(
                world
                    .and_then(|w| w.paintings.band.as_ref())
                    .map(|p| painting(p, 1.)),
            )
            .when(world.is_some(), |h| {
                h.child(fade_from(
                    gt.surface,
                    90.,
                    tokens::BAND_LEFT.0,
                    tokens::BAND_LEFT.1,
                ))
            })
            .child(
                div()
                    .relative()
                    .text_size(px(tokens::TITLE))
                    .text_color(gt.text)
                    .font_family(gt.ty.display)
                    .font_weight(gt.ty.display_weight)
                    .child(name.clone()),
            )
            .child(
                div()
                    .relative()
                    .pb(px(2.))
                    .text_size(px(CAP_TEXT))
                    .text_color(gt.text2)
                    .child(format!("{waiting} waiting")),
            )
            .tooltip(kit::tip(if d < 9 {
                format!("Only {name}'s asks · Ctrl+{}", d + 1)
            } else {
                format!("Only {name}'s asks")
            }))
            .on_popup(
                MouseButton::Right,
                DeskApp::on_right(Target::Desk(Some(d)), cx),
            )
            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.set_only(Some(d), cx)))
    }

    /// The list's head: what waits on him and what he answered, and the
    /// menu; the column's Close puts the list away.
    fn lists(&mut self, t: &Theme, cx: &mut Context<Self>) -> Div {
        let waiting = self.waiting();
        let known = self.reached() == Reached::Some;
        let tab = |id: &'static str, words: &'static str, n: String, on: bool, hot: bool| {
            div()
                .id(id)
                .flex_none()
                .h(px(tokens::CAP + 8.))
                .px(px(GAP_SMALL))
                .flex()
                .items_center()
                .gap(px(GAP_SMALL))
                .rounded(px(tokens::RADIUS))
                .cursor_pointer()
                .when(on, |d| d.bg(t.accent_light()).text_color(t.text))
                .when(!on, |d| {
                    d.text_color(t.text2).hover(|d| d.text_color(t.text))
                })
                .child(words)
                .when(!n.is_empty(), |d| {
                    d.child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if hot { t.needs } else { t.dim })
                            .child(n),
                    )
                })
        };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .gap(px(2.))
            .text_size(px(META))
            // In a narrow list the tabs give way; the buttons stay.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .overflow_hidden()
                    .child(
                        // A count nobody read is not a zero.
                        tab(
                            "list-waiting",
                            "Waiting",
                            if known {
                                waiting.to_string()
                            } else {
                                "–".into()
                            },
                            self.list == List::Waiting,
                            known && waiting > 0,
                        )
                        .tooltip(kit::tip(format!(
                            "{} · J and K step, Ctrl+PgDn from anywhere",
                            self.config.order.label()
                        )))
                        .on_click(
                            cx.listener(|app, _: &ClickEvent, _, cx| {
                                app.set_list(List::Waiting, cx)
                            }),
                        ),
                    )
                    .child(
                        // What he answered is there to read again; how many
                        // is nothing he acts on, and the narrow list needs
                        // the room for the word.
                        tab(
                            "list-answered",
                            "Answered",
                            String::new(),
                            self.list == List::Answered,
                            false,
                        )
                        .tooltip(kit::tip("What you decided, by day, to find again"))
                        .on_click(cx.listener(
                            |app, _: &ClickEvent, _, cx| app.set_list(List::Answered, cx),
                        )),
                    ),
            )
    }

    // ---- The conversation ----

    /// What the Desk has to say (an error until he closes it, a word that
    /// something happened), in the flow at the top of the answer: it
    /// pushes the answer down, never covering the list or the question.
    fn notices(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let notices = frame::notices_in(&self.frame, cx)?;
        Some(
            div()
                .flex_none()
                .px(px(tokens::COLUMN_PAD))
                .pt(px(GAP_SMALL))
                .child(notices)
                .into_any_element(),
        )
    }

    fn conversation(
        &mut self,
        t: &Theme,
        ask: &Ask,
        moment: Option<&Moment>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let key = self.current.clone();
        let desk = key
            .as_ref()
            .map(|k| self.desks[k.0].name())
            .unwrap_or_default();
        // The window wears the ask's world (`wear_world`); its band
        // stands at the head of the answer.
        let world = key.as_ref().and_then(|k| self.world(k.0)).cloned();
        // Each round is one child of the scrolled column, which starts at
        // the round in front (`land`); every round keeps the same room above
        // it, so the one it starts at stands as a first round does.
        self.land(ask, cx);
        self.prose.borrow_mut().begin();
        let round = || {
            div()
                .flex()
                .flex_col()
                .gap(px(tokens::BETWEEN_TURNS))
                .px(px(tokens::COLUMN_PAD))
                .pt(px(tokens::COLUMN_TOP))
        };
        let at = key.as_ref().map_or(0, |k| k.0);
        let mut rounds = vec![];
        for past in &ask.history {
            let pics = self.sent_pictures(t, at, past, cx);
            rounds.push(
                round()
                    .pb(px(tokens::BETWEEN_TURNS - tokens::COLUMN_TOP))
                    .child(self.agent_turn(t, past, false, window, cx))
                    .children(
                        past.answer
                            .as_ref()
                            .map(|_| self.said_turn(t, past, pics, cx)),
                    )
                    .children(past.comments.iter().map(|c| self.comment_turn(t, c, cx))),
            );
        }
        let open = ask.is_open();
        let pics = self.sent_pictures(t, at, ask, cx);
        let stored = (key.as_ref()).and_then(|key| self.stored_beside(t, key, cx));
        rounds.push(
            round()
                // Room for the grip under the last question's field.
                .when(open && !ask.questions.is_empty(), |d| {
                    d.pb(px(ahjo_app_kit::theme::size::GRIP_HIT / 2.))
                })
                .child(self.agent_turn(t, ask, open, window, cx))
                .children(ask.comments.iter().map(|c| self.comment_turn(t, c, cx)))
                .children((!open).then(|| self.said_turn(t, ask, pics, cx)))
                .children(stored),
        );
        let folded = self.config.fold_list;
        let said = world.is_none().then(|| self.sent_line(t, cx)).flatten();
        let named = match moment {
            Some(m) if m.opens => fade(m.open, 0.35, 0.85),
            _ => 1.,
        };
        let head = div()
            .flex_none()
            .h(px(tokens::TOOLS))
            .pl(px(if folded {
                GAP_SMALL
            } else {
                tokens::COLUMN_PAD
            }))
            .pr(px(GAP_SMALL))
            .flex()
            .items_center()
            .gap(px(GAP_SMALL))
            .bg(t.surface)
            .border_b_1()
            .border_color(t.divider)
            .text_size(px(META))
            .text_color(t.text2)
            // With the list away, Update stands here; the list's way back
            // and the menu stay on the rail.
            .when(folded, |d| {
                d.children(self.update_button(t, cx))
                    .child(div().w(px(GAP_SMALL)))
            })
            // In a narrow window the words give way, never the button. The
            // desk's name only tells one desk's asks from another's.
            .child(match said {
                Some(said) if world.is_none() => div().flex_1().min_w_0().child(said),
                _ => div().flex_1().min_w_0().truncate().opacity(named).child(select::label(
                    "ask-id",
                    [
                        (self.many_desks() && world.is_none()).then(|| desk.clone()),
                        Some(ask.id.clone()),
                        (!ask.bead.trim().is_empty()).then(|| ask.bead.clone()),
                    ]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
                    .join(" · "),
                )),
            })
            // Up here, away from the answer's own buttons: it closes the
            // round on no words of the agent's, and waits out an undo.
            // The desk takes neither on a notice, which asks nothing.
            .when(open && !ask.is_notice(), |d| {
                d.child(
                    button(t, "elsewhere", "Answered elsewhere", Kind::Quiet)
                        .debug_selector(|| "elsewhere".into())
                        .tooltip(kit::tip(
                            "You told the agent in its session or by voice: this closes the ask with your words as a note, after a moment to undo",
                        ))
                        .on_click(cx.listener(|app, _: &ClickEvent, _, cx| {
                            app.send(crate::answer::Verdict::Elsewhere, cx)
                        })),
                )
                .child(
                    button(t, "drop", "Drop", Kind::Quiet)
                        .debug_selector(|| "drop".into())
                        .tooltip(kit::tip(
                            "No longer worth answering: this takes it off your list and wakes no agent; its lead ends it later. Your words, if any, go with it, after a moment to undo",
                        ))
                        .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.drop_ask(cx))),
                )
            })
            .child(
                icon_button(t, "web", Icon::External, false)
                    .tooltip(kit::tip("Open on the web desk · O"))
                    .on_click(cx.listener(|app, _: &ClickEvent, _, cx| app.open_on_web(cx))),
            );
        let face = (moment.filter(|m| m.opens).zip(key.as_ref())).map(|(m, key)| {
            let face = self.theme_of(key.0, t);
            let row = m.before.rows.get(key).map(|row| f32::from(row.size.width));
            let width = row.unwrap_or(tokens::FOLDED_ROW.0);
            self.ask_row(t, &face, key, ask, (width, 0., 1.), cx)
        });
        let read = self
            .selecting(
                // The reply waits at the column's foot, where it stands
                // for every ask (AH58); the conversation scrolls above
                // it, fading at an edge with more beyond it rather than
                // cut.
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .flex()
                    .flex_col()
                    .child(
                        pane::scroll("turns")
                            .debug_selector(|| "turns".into())
                            .track_scroll(&self.turns)
                            .flex_initial()
                            .children(rounds),
                    )
                    .children(fades(&self.turns, t.surface)),
                cx,
            )
            .into_any_element();
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(t.surface)
            .children(world.as_ref().map(|w| self.headed(t, band(t, w), cx)))
            .child(head)
            .children(self.notices(cx))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .relative()
                    .flex()
                    .flex_col()
                    .children(self.opening(t, moment, read, face)),
            )
            .when(!open, |d| d.child(self.marks_list(t, ask, window, cx)))
            .child(if open {
                self.composer(t, ask, window, cx)
            } else {
                self.sent_note(t, ask, cx)
            })
            .into_any_element()
    }

    /// Where the words go on an ask already answered: that it was sent, and
    /// when; or that he dropped it. While its session has not heard, that too, and
    /// a press to have it told.
    fn sent_note(&self, t: &Theme, ask: &Ask, cx: &mut Context<Self>) -> AnyElement {
        let sent = |a: &model::Answer| match &a.via {
            Some(via) => format!("Sent on {via} {}", age(&a.at)),
            None => format!("Sent {}", age(&a.at)),
        };
        let note = match (&ask.answer, ask.taken_off()) {
            (Some(a), Some(off)) => format!("{} · {} · read only", sent(a), off.to_lowercase()),
            (Some(a), None) => format!("{} · read only", sent(a)),
            (None, Some(off)) => format!("{off} {} · read only", age(ask.left_at())),
            (None, None) => "Read only".into(),
        };
        let key = self.current.clone();
        let telling = key.as_ref().and_then(|key| self.untold(key.0, ask));
        let untold = telling.zip(key).map(|(telling, key)| {
            let by = crate::panel::asker(ask);
            let (words, act) = match telling {
                crate::desk::Telling::Unsure => {
                    (format!("{by} may not have been told"), "Tell again…")
                }
                _ => (format!("{by} has not been told yet"), "Tell a session…"),
            };
            div()
                .flex()
                .items_center()
                .gap(px(GAP_SMALL))
                .debug_selector(|| "untold".into())
                .child(div().flex_1().min_w_0().child(words))
                .when(telling != crate::desk::Telling::Held, |d| {
                    d.child(
                        button(t, "tell-now", act, Kind::Quiet)
                            .debug_selector(|| "tell-now".into())
                            .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| {
                                app.tell_now(key.clone(), cx)
                            })),
                    )
                })
        });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(GAP_SMALL))
            .p(px(GAP))
            .border_t_1()
            .border_color(t.divider)
            .bg(t.surface)
            .text_size(px(META))
            .text_color(t.text2)
            .children(untold)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(GAP_SMALL))
                    .child(div().size(px(tokens::DOT)).rounded_full().bg(t.done))
                    .child(note),
            )
            .into_any_element()
    }

    /// `head` with what is said of his last answer over it, while the list
    /// does not show it: it moves nothing under it.
    fn headed(&self, t: &Theme, head: Div, cx: &mut Context<Self>) -> Div {
        head.relative().children(self.said_over(t, 0., cx))
    }

    /// What is said of his answers, over what it is put in, `under` its top.
    fn said_over(&self, t: &Theme, under: f32, cx: &mut Context<Self>) -> Option<Div> {
        self.sent_line(t, cx).map(|said| {
            div()
                .absolute()
                .top(px(under + GAP_SMALL))
                .left(px(GAP_SMALL))
                .right(px(GAP_SMALL))
                .flex()
                .child(
                    div()
                        .min_w_0()
                        .px(px(GAP_SMALL))
                        .py(px(4.))
                        .rounded(px(tokens::RADIUS))
                        .bg(t.surface)
                        .child(said),
                )
        })
    }

    /// Nothing left to answer, coming up once the last ask is gone.
    fn arriving_clear(&self, moment: Option<&Moment>, clear: AnyElement) -> AnyElement {
        let shown = moment
            .filter(|m| m.opens)
            .map_or(1., |m| fade(m.open, 0.2, 1.));
        div()
            .size_full()
            .opacity(shown)
            .child(clear)
            .into_any_element()
    }

    /// The size of the ask's title: its world's, else the Desk's.
    fn title_size(&self) -> f32 {
        self.current
            .as_ref()
            .and_then(|k| self.world(k.0))
            .and_then(|w| w.title)
            .unwrap_or(tokens::TITLE)
    }

    /// Whether the asks listed come from more than one desk: only then
    /// does a desk's name tell anything.
    fn many_desks(&self) -> bool {
        let listed = self.listed();
        listed.iter().any(|k| k.0 != listed[0].0)
    }

    /// What the agent put to him in one round: who and when, the title,
    /// the question, then its options or questions after a breath.
    fn agent_turn(
        &mut self,
        t: &Theme,
        round: &Ask,
        now: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let by = crate::panel::named_asker(round).unwrap_or("The agent");
        // An answered ask's own round reads as the ask, not as history.
        let past = !now
            && self
                .current_ask()
                .is_none_or(|a| a.round() != round.round());
        // The first round is not worth a word.
        let meta = if round.round() > 1 {
            format!(
                "{by} · round {} · {}",
                round.round(),
                age(&round.created_at)
            )
        } else {
            format!("{by} · {}", age(&round.created_at))
        };
        let meta = match &round.follows {
            Some(last) => format!("{meta} · follows {last}"),
            None => meta,
        };
        let mut turn = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(META))
                    .text_color(t.dim)
                    .flex()
                    .children(round.ending().map(|e| {
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .text_color(ending_ink(t, e))
                            .child(readable(&self.prose, t, e.name(), BLOCK))
                    }))
                    .child(div().min_w_0().truncate().child(readable(
                        &self.prose,
                        t,
                        match round.ending() {
                            Some(_) => format!(" · {meta}"),
                            None => meta,
                        },
                        // One line with the ending before it.
                        if round.is_notice() { "" } else { BLOCK },
                    ))),
            )
            .child(
                div()
                    .mt(px(tokens::META_TO_TITLE))
                    .font_family(t.ty.display)
                    .text_size(px(self.title_size()))
                    .font_weight(t.ty.display_weight)
                    .line_height(relative(tokens::TITLE_LEADING))
                    .when(past, |d| d.text_color(t.text2))
                    .child(readable(&self.prose, t, round.title.clone(), BLOCK)),
            );
        if !round.question.trim().is_empty() && round.question.trim() != round.title.trim() {
            turn = turn.child(
                prose(
                    t,
                    readable(&self.prose, t, round.question.trim(), BLOCK),
                    past,
                )
                .mt(px(tokens::TITLE_TO_QUESTION))
                .text_color(t.text2),
            );
        }
        if round.is_notice() {
            turn = turn.child(
                prose(
                    t,
                    readable(&self.prose, t, round.outcome.trim(), BLOCK),
                    past,
                )
                .mt(px(tokens::TITLE_TO_QUESTION))
                .text_color(t.text2),
            );
            for (head, words) in [
                ("Evidence", &round.evidence),
                ("What it taught", &round.retro),
            ] {
                if words.trim().is_empty() {
                    continue;
                }
                turn = turn
                    .child(
                        prose(t, readable(&self.prose, t, head, BLOCK), past)
                            .mt(px(tokens::BEFORE_OPTIONS))
                            .font_weight(FontWeight::BOLD),
                    )
                    .child(
                        prose(t, readable(&self.prose, t, words.trim(), BLOCK), past)
                            .mt(px(tokens::CARD_LINES))
                            .text_color(t.text2),
                    );
            }
        }
        if let Some(doc) = &round.doc {
            turn = turn.child(
                div()
                    .mt(px(tokens::TITLE_TO_QUESTION))
                    .text_size(px(META))
                    .text_color(t.text2)
                    .child(readable(
                        &self.prose,
                        t,
                        format!("Document: {}", doc.name),
                        BLOCK,
                    )),
            );
        }
        if past {
            let shown: Vec<String> = round
                .all_media()
                .iter()
                .map(|m| {
                    if m.caption.is_empty() {
                        m.file_name().to_string()
                    } else {
                        m.caption.clone()
                    }
                })
                .collect();
            if !shown.is_empty() {
                turn = turn.child(
                    div()
                        .mt(px(tokens::TITLE_TO_QUESTION))
                        .text_size(px(META))
                        .text_color(t.dim)
                        .child(readable(
                            &self.prose,
                            t,
                            format!("Showed: {}", shown.join(" · ")),
                            BLOCK,
                        )),
                );
            }
        }
        match round.form() {
            Form::Grill => {
                let at = self.draft().at;
                for (i, q) in round.questions.iter().enumerate() {
                    let section = self.question_section(
                        t,
                        round,
                        i,
                        q,
                        now && at == Some(i),
                        now,
                        window,
                        cx,
                    );
                    turn = turn.child(
                        div()
                            .mt(px(if i == 0 {
                                tokens::BEFORE_OPTIONS
                            } else {
                                tokens::BETWEEN_QUESTIONS
                            }))
                            .child(section),
                    );
                }
            }
            _ => {
                if !round.options.is_empty() {
                    turn = turn.child(
                        self.option_cards(t, round, now, cx)
                            .mt(px(tokens::BEFORE_OPTIONS)),
                    );
                } else if !round.recommend.trim().is_empty() {
                    turn = turn.child(
                        crate::panel::signed(
                            &self.prose,
                            t,
                            &round.recommend,
                            &crate::panel::asker(round),
                        )
                        .mt(px(tokens::BEFORE_OPTIONS)),
                    );
                }
            }
        }
        let words = [
            round.title.trim(),
            round.question.trim(),
            round.outcome.trim(),
            round.evidence.trim(),
            round.retro.trim(),
        ]
        .iter()
        .filter(|w| !w.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join("\n\n");
        turn.on_popup(
            MouseButton::Right,
            DeskApp::on_right(Target::Words(words), cx),
        )
    }

    // ---- His marks ----

    fn marks_list(
        &mut self,
        t: &Theme,
        ask: &Ask,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let numbered = self.numbered();
        if numbered.is_empty() {
            return div().into_any_element();
        }
        let doc = ask.doc.as_ref().map(|d| d.text.as_str());
        let items = self.items();
        let fixed = self.read_only();
        let mut rows = div().flex().flex_col();
        for (n, m) in numbered {
            let on = self.selected.as_deref() == Some(&m.id);
            let ink = rgb(tokens::ink(m.color.as_deref()));
            let place = m
                .media
                .as_ref()
                .and_then(|id| items.iter().find(|i| &i.media.id == id))
                .map(|i| {
                    if i.tag.is_empty() {
                        String::new()
                    } else {
                        format!("{} · ", i.tag)
                    }
                })
                .unwrap_or_default();
            let what = format!("{place}{}", marks::what(&m, doc));
            let id = m.id.clone();
            let gone = m.id.clone();
            let row = div()
                .id(SharedString::from(format!("mark-{}", m.id)))
                .debug_selector({
                    let id = m.id.clone();
                    move || format!("mark-{id}")
                })
                .flex()
                .flex_col()
                .gap(px(4.))
                .px(px(GAP))
                .py(px(GAP_SMALL))
                .when(on, |d| d.bg(t.accent_light()))
                .hover(|d| d.bg(t.accent_soft()))
                .cursor_pointer()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(GAP_SMALL))
                        .child(number(t, n, ink))
                        .child(div().text_size(px(META)).text_color(t.text2).child(what))
                        .child(div().flex_1())
                        .when(!fixed, |d| {
                            d.child(
                                button(
                                    t,
                                    SharedString::from(format!("drop-{}", m.id)),
                                    "Remove",
                                    Kind::Quiet,
                                )
                                .on_click(cx.listener(
                                    move |app, _: &ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        app.delete_mark(&gone, cx)
                                    },
                                )),
                            )
                        }),
                )
                .child(if m.text.trim().is_empty() {
                    div()
                        .text_color(t.dim)
                        .text_size(px(META))
                        .child("No words on it")
                        .into_any_element()
                } else {
                    prose(t, m.text.trim().to_string(), false)
                        .line_clamp(2)
                        .into_any_element()
                })
                .on_popup(
                    MouseButton::Right,
                    DeskApp::on_right(Target::Mark(m.id.clone()), cx),
                )
                .on_click(cx.listener(move |app, _: &ClickEvent, _, cx| app.open_mark(&id, cx)));
            rows = rows.child(row);
        }
        div()
            .flex_none()
            .border_t_1()
            .border_color(t.divider)
            .bg(t.surface)
            .child(
                div()
                    .px(px(GAP))
                    .pt(px(GAP_SMALL))
                    .text_size(px(META))
                    .text_color(t.dim)
                    .child(if fixed {
                        "Your marks, as sent"
                    } else {
                        "Your marks · they go with your words"
                    }),
            )
            .child(
                pane::scroll("marks")
                    .max_h(px(tokens::MARKS_MAX_H))
                    .child(rows),
            )
            .into_any_element()
    }

    // ---- His words ----

    /// His turn, its words copied by a right click.
    pub(crate) fn said_turn(
        &self,
        t: &Theme,
        round: &Ask,
        pictures: Option<Div>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let words = round
            .answer
            .as_ref()
            .map(|a| a.comment.trim().to_string())
            .unwrap_or_default();
        div()
            .on_popup(
                MouseButton::Right,
                DeskApp::on_right(Target::Words(words), cx),
            )
            .child(his_turn(&self.prose, t, round, pictures))
            .into_any_element()
    }

    /// A comment between rounds, its words copied by a right click.
    fn comment_turn(&self, t: &Theme, c: &model::Comment, cx: &mut Context<Self>) -> AnyElement {
        div()
            .on_popup(
                MouseButton::Right,
                DeskApp::on_right(Target::Words(c.text.trim().to_string()), cx),
            )
            .child(comment(
                &self.prose,
                t,
                c,
                c.is_user || self.config.is_his(&c.author),
            ))
            .into_any_element()
    }

    fn composer(
        &mut self,
        t: &Theme,
        ask: &Ask,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.answer_card(t, ask, window, cx)
    }

    /// Where the pictures go, when the ask in front has none or there is
    /// none: the room of desk `d`'s world, the stage painting whole and centred, under the answer's
    /// shadow at the left, moving while someone is there where the world has
    /// a clip of it (`rest`); a theme's own art outside a world. A stage
    /// narrower than [`tokens::REST_MIN`] drops it first and stays its
    /// ground, so the answer keeps its place and width.
    fn at_rest(
        &self,
        t: &Theme,
        wide: f32,
        d: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let world = d.and_then(|d| self.world(d));
        let room = div().size_full().relative().overflow_hidden().bg(t.surface);
        if wide < tokens::REST_MIN {
            return room.into_any_element();
        }
        let art = match world {
            Some(w) => w.paintings.stage.as_ref().map(|p| painting(p, 1.)),
            None => Some(
                layer().opacity(t.art.empty_show).child(
                    img(t.art.empty.clone())
                        .size_full()
                        .object_fit(ObjectFit::Cover),
                ),
            ),
        };
        let moving = d.and_then(|d| self.moving_stage(d, cx));
        let moving = moving.map(|(frame, shows)| painting(&frame, shows));
        // The world's air over its painting, under the answer's shadow. A
        // stage that moves has its own.
        let air = world
            .filter(|_| !cx.reduce_motion() && !d.is_some_and(|d| self.stage_moves(d)))
            .and_then(|w| w.air.zip(w.paintings.stage.as_ref()))
            .map(|(air, _)| crate::air::layer(air, self.air.clone()));
        let seen = self.rest.seen.clone();
        room.debug_selector(|| "stage-rest".into())
            .child(
                canvas(move |b, _, _| seen.set(Some(b.size)), |_, _, _, _| {})
                    .absolute()
                    .size_full(),
            )
            .children(art)
            .children(moving)
            .children(air)
            .children(veil(
                t.surface,
                90.,
                tokens::REST_VEIL,
                tokens::REST_VEIL_AT,
            ))
            .on_mouse_move(cx.listener(move |app, _, window, cx| {
                if app.air.stir() {
                    window.refresh();
                }
                if let Some(d) = d {
                    app.wake_stage(d, cx);
                }
            }))
            .into_any_element()
    }
}

impl DeskApp {
    /// Files stay out of the writing area until he asks to see them.
    pub(crate) fn files_button(
        &self,
        t: &Theme,
        count: usize,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let label = match (self.uploading(), count) {
            (0, 0) => return None,
            (0, 1) => "1 file".to_owned(),
            (0, n) => format!("{n} files"),
            _ => "Adding…".to_owned(),
        };
        let button = button(t, "files", label, Kind::Plain)
            .h(px(tokens::SEND_H))
            .debug_selector(|| "answer-files".into());
        Some(button.when(count > 0, |b| {
            b.tab_index(0).on_popup_hover(
                &self.files_opener,
                popup::to_page(cx.weak_entity(), |app, spot, _, cx| {
                    if !app.frame.read(cx).stack.is_empty() || app.draft().attachments.is_empty() {
                        return;
                    }
                    let list = popup::drawn(&cx.entity(), |app, _, cx| app.file_list(cx), cx);
                    app.frame.update(cx, |frame, cx| {
                        frame.open_popup(
                            "files",
                            popup::Popup::beside(spot, list).until_leave(),
                            cx,
                        );
                    });
                }),
            )
        }))
    }

    fn file_list(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let draft = self.draft();
        let (at, _) = self.current.as_ref()?;
        let t = theme(cx).clone();
        let mut list = pane::scroll("answer-file-list")
            .w(px(tokens::MENU_W))
            .max_h(px(5. * tokens::SEND_H))
            .p(px(GAP_SMALL));
        for id in &draft.attachments {
            let url = crate::desk::attachment_url(&self.desks.get(*at)?.place.url, id);
            let given = draft.file_names.get(id).cloned();
            let name = given
                .or_else(|| crate::desk::attached_name(id))
                .unwrap_or_else(|| id.clone());
            let remove = id.clone();
            let selector = format!("open-{id}");
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .h(px(tokens::SEND_H))
                    .child(
                        kit::cross(&t, format!("remove-{id}"))
                            .tab_index(0)
                            .tooltip(kit::tip("Remove from answer"))
                            .on_click(cx.listener(move |app, _, window, cx| {
                                app.unpaste(&remove, cx);
                                if app.draft().attachments.is_empty() {
                                    frame::dismiss_top(&app.frame, window, cx);
                                }
                            })),
                    )
                    .child(
                        button(
                            &t,
                            SharedString::from(format!("open-{id}")),
                            name.clone(),
                            Kind::Quiet,
                        )
                        .flex_1()
                        .min_w_0()
                        .justify_start()
                        .truncate()
                        .tab_index(0)
                        .debug_selector(move || selector.clone())
                        .tooltip(kit::tip(name))
                        .on_click(move |_, _, cx| cx.open_url(&url)),
                    ),
            );
        }
        Some(list.into_any_element())
    }

    /// The pictures that went with a sent answer, at a size to recognise.
    pub(crate) fn sent_pictures(
        &mut self,
        t: &Theme,
        desk: usize,
        round: &Ask,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let files = &round.answer.as_ref()?.attachments;
        if files.is_empty() {
            return None;
        }
        let mut strip = div().flex().flex_wrap().gap(px(GAP_SMALL));
        for file in files {
            let id = &file.id;
            let url = crate::desk::attachment_url(&self.desks[desk].place.url, id);
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("sent-{}-{id}", round.id)))
                    .cursor_pointer()
                    .tooltip(kit::tip(if file.name.is_some() {
                        "Download the file"
                    } else {
                        "Open it whole in the browser"
                    }))
                    .on_click(move |_, _, cx| cx.open_url(&url))
                    .child(self.pasted_thumb(t, desk, id, file.name.as_ref(), cx)),
            );
        }
        Some(strip)
    }

    fn pasted_thumb(
        &mut self,
        t: &Theme,
        desk: usize,
        id: &str,
        name: Option<&String>,
        cx: &mut Context<Self>,
    ) -> Div {
        let h = tokens::PASTED_H;
        let frame = div()
            .h(px(h))
            .rounded(px(tokens::RADIUS))
            .overflow_hidden()
            .border_1()
            .border_color(t.divider)
            .bg(t.raised);
        if let Some(name) = name {
            return frame
                .flex()
                .items_center()
                .px(px(GAP))
                .max_w(px(h * 4.))
                .child(div().truncate().child(name.clone()));
        }
        match self.pasted_picture(desk, id, cx) {
            Some(crate::app::Pic::Ready {
                image, w, h: ih, ..
            }) => {
                let w = (w / ih.max(1.) * h).clamp(h * 0.5, h * 3.);
                frame
                    .w(px(w))
                    .child(img(image.clone()).size_full().object_fit(ObjectFit::Cover))
            }
            Some(crate::app::Pic::Failed(e)) => frame
                .w(px(h * 1.5))
                .p(px(4.))
                .text_size(px(tokens::CAP_TEXT))
                .text_color(t.error)
                .child(e.clone()),
            _ => frame.w(px(h * 1.5)),
        }
    }
}

/// How a hands job's check came out, or that it runs: its words are the
/// conversation's, selected and copied as they are.
pub(crate) fn check_block(
    sel: &std::cell::RefCell<Selectable>,
    t: &Theme,
    c: &model::Check,
) -> Div {
    let (head, ink) = match (c.running, c.ok) {
        (true, _) => ("Checking out/… up to a minute".to_string(), t.text2),
        (_, true) => (format!("Check passed · {}", c.summary), t.done),
        _ => (format!("Check failed · {}", c.summary), t.error),
    };
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .p(px(GAP_SMALL))
        .rounded(px(tokens::RADIUS))
        .border_1()
        .border_color(alpha(ink, 0.5))
        .child(
            div()
                .text_size(px(META))
                .text_color(ink)
                .child(readable(sel, t, head, LINE)),
        )
        .when(!c.running, |d| {
            d.children(c.lines.iter().map(|l| {
                let line = format!("{} {}", if l.ok { "✓" } else { "✗" }, l.text);
                div()
                    .text_size(px(META))
                    .text_color(if l.ok { t.text2 } else { t.error })
                    .child(readable(sel, t, line, LINE))
            }))
        })
}

pub(crate) fn answer_unclear_tip() -> String {
    "The question does not say enough to answer: it goes back to be asked again".into()
}

/// His answer to a round, as the desk keeps it: his turn in the dialogue.
fn his_turn(
    sel: &std::cell::RefCell<Selectable>,
    t: &Theme,
    round: &Ask,
    pictures: Option<Div>,
) -> AnyElement {
    let Some(a) = &round.answer else {
        return match &round.dropped {
            Some(d) => dropped_turn(sel, t, d),
            None => div().into_any_element(),
        };
    };
    let what = verdict_words(a, round);
    let doc = round.doc.as_ref().map(|d| d.text.as_str());
    let marks: Vec<String> = round
        .marks
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let words = m.text.trim();
            format!(
                "#{} {}{}",
                i + 1,
                marks::what(m, doc),
                if words.is_empty() {
                    String::new()
                } else {
                    format!(": {words}")
                }
            )
        })
        .collect();
    div()
        .ml(px(tokens::REPLY_INDENT))
        .flex()
        .flex_col()
        .gap(px(4.))
        .p(px(GAP))
        .rounded(px(tokens::RADIUS))
        .bg(t.accent_light())
        .border_1()
        .border_color(alpha(t.accent, 0.35))
        .child(
            div()
                .text_size(px(META))
                .text_color(t.text2)
                .child(readable(
                    sel,
                    t,
                    format!("You · {what} · {}", age(&a.at)),
                    BLOCK,
                )),
        )
        .when(!a.comment.trim().is_empty(), |d| {
            d.child(prose(t, readable(sel, t, a.comment.trim(), BLOCK), false))
        })
        .children(pictures)
        .children(
            round
                .check
                .as_ref()
                .filter(|c| !c.running)
                .map(|c| check_block(sel, t, c)),
        )
        .children(marks.into_iter().map(|m| {
            div()
                .text_size(px(META))
                .text_color(t.text2)
                .child(readable(sel, t, m, LINE))
        }))
        .into_any_element()
}

/// His turn on an ask he dropped: that he did, when, and his words.
fn dropped_turn(
    sel: &std::cell::RefCell<Selectable>,
    t: &Theme,
    d: &crate::model::Dropped,
) -> AnyElement {
    div()
        .ml(px(tokens::REPLY_INDENT))
        .flex()
        .flex_col()
        .gap(px(4.))
        .p(px(GAP))
        .rounded(px(tokens::RADIUS))
        .border_1()
        .border_color(t.divider)
        .child(
            div()
                .text_size(px(META))
                .text_color(t.text2)
                .child(readable(
                    sel,
                    t,
                    format!("You · Dropped, unanswered · {}", age(&d.at)),
                    BLOCK,
                )),
        )
        .when(!d.comment.trim().is_empty(), |el| {
            el.child(prose(t, readable(sel, t, d.comment.trim(), BLOCK), false))
        })
        .into_any_element()
}

/// A layer over the whole of what it stands in.
fn layer() -> Div {
    div().absolute().top_0().left_0().size_full()
}

/// A painting filling what it stands in, cropped to its shape around its
/// middle, `show` of it.
fn painting(p: &std::sync::Arc<gpui::RenderImage>, show: f32) -> Div {
    layer()
        .opacity(show)
        .child(img(p.clone()).size_full().object_fit(ObjectFit::Cover))
}

/// `ground` laid over a painting from one edge (`angle`, as CSS draws a
/// gradient: 90 from the left, 0 from the foot): `near` of it at the edge,
/// gone at `gone` of the way across.
fn fade_from(ground: Hsla, angle: f32, near: f32, gone: f32) -> Div {
    layer().bg(gpui::linear_gradient(
        angle,
        gpui::linear_color_stop(alpha(ground, near), 0.),
        gpui::linear_color_stop(alpha(ground, 0.), gone),
    ))
}

/// `ground` over a painting from one edge in two steps: `near` of it at
/// the edge, `mid` at `at.0`, gone at `at.1`. A gradient has two stops, so
/// two lie over each other: the far one holds `mid` up to `at.0`, the near
/// one adds what brings the edge to `near`.
fn veil(ground: Hsla, angle: f32, (near, mid): (f32, f32), at: (f32, f32)) -> Vec<Div> {
    let far = layer().bg(gpui::linear_gradient(
        angle,
        gpui::linear_color_stop(alpha(ground, mid), at.0),
        gpui::linear_color_stop(alpha(ground, 0.), at.1),
    ));
    let more = 1. - (1. - near) / (1. - mid).max(0.001);
    vec![far, fade_from(ground, angle, more.clamp(0., 1.), at.0)]
}

/// The world of the ask in front, at the head of the answer: the band
/// painted for it fading down into the answer's ground, its name at the
/// calm left in its display face, its letters spaced as the world asks.
fn band(t: &Theme, w: &crate::world::World) -> Div {
    let style = &w.name_style;
    let size = style.size.unwrap_or(tokens::WORLD_NAME);
    let name = if style.upper {
        w.name.to_uppercase()
    } else {
        w.name.clone()
    };
    let mut written = div()
        .absolute()
        .left(px(tokens::COLUMN_PAD))
        .bottom(px(GAP_SMALL + 2.))
        .flex()
        .text_size(px(size))
        .line_height(relative(1.))
        .text_color(t.text)
        .font_family(t.ty.display)
        .font_weight(t.ty.display_weight);
    // Text has no spacing of its own between letters: each stands apart.
    written = if style.track > 0.05 {
        written
            .gap(px(size * style.track))
            .children(name.chars().map(|c| div().flex_none().child(c.to_string())))
    } else {
        written.child(name)
    };
    div()
        .debug_selector(|| "world-band".into())
        .flex_none()
        .relative()
        .overflow_hidden()
        .h(px(tokens::BAND))
        .bg(t.surface)
        .children(w.paintings.band.as_ref().map(|p| painting(p, 1.)))
        .child(fade_from(
            t.surface,
            0.,
            tokens::BAND_FOOT.0,
            1. - tokens::BAND_FOOT.1,
        ))
        .child(fade_from(
            t.surface,
            90.,
            tokens::BAND_LEFT.0,
            tokens::BAND_LEFT.1,
        ))
        .child(written)
}

/// A scrolled column's edges where it has more beyond them: its `ground`
/// over the last of what shows, so a card reads as going on rather than
/// cut through a line.
fn fades(scroll: &gpui::ScrollHandle, ground: Hsla) -> Vec<Div> {
    let at = -f32::from(scroll.offset().y);
    let most = f32::from(scroll.max_offset().y);
    let fade = |angle: f32| {
        div()
            .absolute()
            .left_0()
            .right_0()
            .h(px(tokens::FADE))
            .bg(gpui::linear_gradient(
                angle,
                gpui::linear_color_stop(alpha(ground, 0.), 0.),
                gpui::linear_color_stop(ground, 1.),
            ))
    };
    let mut fades = vec![];
    if at > 0.5 {
        fades.push(fade(0.).top_0());
    }
    if most - at > 0.5 {
        fades.push(fade(180.).bottom_0());
    }
    fades
}

/// What he said on an ask, in its row: the options he chose lifted as
/// their cards are, his words in quotes.
fn said_line(t: &Theme, g: &Gist) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .font_family(t.ty.reading)
        .text_size(px(META))
        .line_height(relative(1.35))
        // The options he chose, in one line and in the ink; a box around
        // each stacked them down the row like a list of buttons.
        .children((!g.picks.is_empty()).then(|| {
            div()
                .min_w_0()
                .line_clamp(2)
                .text_ellipsis()
                .text_color(t.text)
                .font_weight(FontWeight::SEMIBOLD)
                .child(format!("✓ {}", g.picks.join(" · ")))
        }))
        .children((!g.words.is_empty()).then(|| {
            div()
                .min_w_0()
                .line_clamp(3)
                .text_ellipsis()
                .text_color(t.text2)
                .child(format!("“{}”", g.words))
        }))
}

/// A row's quiet line: its parts kept whole, a part that does not fit
/// going down a line rather than cut to a stub, and how long it has
/// waited last.
/// A notice's ending in its colour. Blocked is not `needs`, which means
/// that something waits on him.
fn ending_ink(t: &Theme, ending: model::Ending) -> Hsla {
    match ending {
        model::Ending::Finished => t.done,
        model::Ending::Failed => t.error,
        model::Ending::Blocked => t.accent,
    }
}

/// A row's quiet line; on a notice its ending comes first.
fn meta_line(t: &Theme, ending: Option<model::Ending>, meta: &[String], when: String) -> Div {
    div()
        .flex()
        .flex_wrap()
        // A space's width, so a part's dot sits evenly between words.
        .gap_x(px(CAP_TEXT * 0.6))
        .text_size(px(CAP_TEXT))
        .text_color(t.text2)
        .children(ending.map(|e| {
            div()
                .whitespace_nowrap()
                .text_color(ending_ink(t, e))
                .child(e.name())
        }))
        .children(
            meta.iter()
                .cloned()
                .chain(std::iter::once(when))
                .enumerate()
                .map(|(i, part)| {
                    div()
                        .whitespace_nowrap()
                        .child(if i == 0 && ending.is_none() {
                            part
                        } else {
                            format!("· {part}")
                        })
                }),
        )
}

/// `n` things, the word in the plural from two.
fn counted(n: usize, thing: &str) -> String {
    if n == 1 {
        format!("1 {thing}")
    } else {
        format!("{n} {thing}s")
    }
}

/// What his answer came to, in a few words, and where he gave it when it was
/// not here: a chat's never looks like one he sent himself.
fn verdict_words(a: &model::Answer, round: &Ask) -> String {
    let words = match a.verdict.as_str() {
        "pick" => format!("Chose {}", a.options.join(", ")),
        "accept" => "Looks good".into(),
        "send back" => "Sent back".into(),
        "acknowledge" => "Done".into(),
        "reject" => "Rejected".into(),
        "marks" => match (round.marks.len(), a.attachments.len()) {
            (0, 0) => "Your words".into(),
            (0, 1) => "Your words and a file".into(),
            (0, n) => format!("Your words and {n} files"),
            (1, _) => "Your words and a mark".into(),
            (n, _) => format!("Your words and {n} marks"),
        },
        "elsewhere" => "Answered elsewhere".into(),
        "close work" => "Closed work".into(),
        "grill" => format!("Answered {} of {}", a.answers.len(), round.questions.len()),
        v => v.to_string(),
    };
    words + &a.given_on()
}

/// A word in the exchange between rounds: his (under his name on the
/// desks, `Config::user`) to the right, the agent's to the left.
fn comment(
    sel: &std::cell::RefCell<Selectable>,
    t: &Theme,
    c: &model::Comment,
    his: bool,
) -> AnyElement {
    div()
        .when(his, |d| d.ml(px(tokens::REPLY_INDENT)))
        .when(!his, |d| d.mr(px(tokens::REPLY_INDENT)))
        .flex()
        .flex_col()
        .gap(px(2.))
        .p(px(GAP_SMALL + 2.))
        .rounded(px(tokens::RADIUS))
        .border_1()
        .border_color(t.divider)
        .child(div().text_size(px(META)).text_color(t.dim).child(readable(
            sel,
            t,
            format!(
                "{} · {}",
                if his { "You" } else { c.author.as_str() },
                age(&c.at)
            ),
            BLOCK,
        )))
        .child(prose(t, readable(sel, t, c.text.trim(), BLOCK), false))
        .into_any_element()
}

const READING_DESKS: &str = "Reaching the desks…";

fn no_desks(t: &Theme) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(GAP))
        .child(div().text_size(px(tokens::TITLE)).font_weight(FontWeight::SEMIBOLD).child("No desks yet"))
        .child(div().text_color(t.text2).child("Name one with --desk Name=http://127.0.0.1:7320, AHJO_DESK_DESKS, or \"desks\" in desk.json: the others on its host are found from it."))
        .into_any_element()
}

/// Words to read: the theme's reading face.
fn prose(t: &Theme, words: impl IntoElement, faint: bool) -> Div {
    div()
        .font_family(t.ty.reading)
        .text_size(px(t.ty.read))
        .line_height(relative(ty::READ_LEADING))
        .text_color(if faint { t.text2 } else { t.text })
        .child(words)
}

/// A small toggle: on, filled; a dot in `state`'s colour when given.
pub(crate) fn chip(
    t: &Theme,
    id: impl Into<gpui::ElementId>,
    words: &str,
    on: bool,
    state: Option<Hsla>,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(tokens::CAP + 4.))
        .px(px(GAP_SMALL + 2.))
        .rounded(px(tokens::RADIUS))
        .border_1()
        .border_color(if on { t.accent } else { t.divider })
        .when(on, |d| d.bg(t.accent).text_color(t.on_accent()))
        .when(!on, |d| d.hover(|d| d.bg(t.accent_soft())))
        .cursor_pointer()
        .text_size(px(META))
        .max_w_full()
        .children(state.map(|c| div().size(px(6.)).rounded_full().bg(c)))
        // A name longer than the column ends in an ellipsis, not past it.
        .child(div().min_w_0().truncate().child(words.to_string()))
}

/// How many asks wait on a desk, on its tile's corner: a pill that grows
/// with its digits, ringed in the rail's ground so it stands off the
/// painting (a circle held "10" past its edge).
fn waiting_count(t: &Theme, n: usize) -> Div {
    div()
        .flex_none()
        .h(px(tokens::COUNT))
        // Sized by its digits: drawn in a corner, it would not grow.
        .w(px(tokens::COUNT
            + tokens::COUNT_TEXT
                * 0.6
                * (n.to_string().len() - 1) as f32))
        .rounded_full()
        .border_2()
        .border_color(t.bg)
        .flex()
        .items_center()
        .justify_center()
        .bg(t.needs)
        .text_color(t.term_bg)
        .text_size(px(tokens::COUNT_TEXT))
        .font_weight(FontWeight::BOLD)
        .child(n.to_string())
}

/// A number on a mark's ink, as the surface draws it.
pub(crate) fn number(t: &Theme, n: usize, ink: Hsla) -> Div {
    div()
        .flex_none()
        .size(px(tokens::BADGE))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(ink)
        .text_color(t.term_bg)
        .text_size(px(tokens::BADGE_TEXT))
        .font_weight(FontWeight::BOLD)
        .child(n.to_string())
}

/// A square button holding an icon: lit when `on`; its name and key go
/// in its tooltip.
pub fn icon_button(
    t: &Theme,
    id: impl Into<gpui::ElementId>,
    icon: Icon,
    on: bool,
) -> Stateful<Div> {
    let (ink, hover) = (t.text2, t.text);
    div()
        .id(id)
        .flex_none()
        .size(px(tokens::ICON_BUTTON))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(tokens::RADIUS + 1.))
        .cursor_pointer()
        .when(on, |d| {
            d.bg(t.accent).child(icon.draw(tokens::ICON, t.on_accent()))
        })
        .when(!on, |d| {
            d.hover(|d| d.bg(t.accent_soft())).group("icon").child(
                icon.draw(tokens::ICON, ink)
                    .group_hover("icon", |d| d.text_color(hover)),
            )
        })
}

/// The kit's button, its words at the Desk's size.
pub fn button(
    t: &Theme,
    id: impl Into<gpui::ElementId>,
    text: impl Into<SharedString>,
    kind: Kind,
) -> Stateful<Div> {
    kit::button(t, id, text, kind).text_size(px(META))
}

/// The recommendation's reason, after the option's name it starts with,
/// as a sentence of its own.
pub(crate) fn rest_of(recommend: &str, name: &str) -> String {
    let rest = recommend
        .trim()
        .strip_prefix(name)
        .map(|r| r.trim_start_matches([':', '.', ',', '—', '-', ' ']))
        .unwrap_or(recommend);
    let mut letters = rest.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => String::new(),
    }
}

/// How long ago, in the largest unit that says it.
fn age(at: &str) -> String {
    let Ok(at) = time::OffsetDateTime::parse(at, &time::format_description::well_known::Rfc3339)
    else {
        return String::new();
    };
    let mins = (time::OffsetDateTime::now_utc() - at)
        .whole_minutes()
        .max(0);
    match mins {
        0 => "just now".into(),
        m if m < 60 => format!("{m} min ago"),
        m if m < 60 * 48 => format!("{} h ago", m / 60),
        m => format!("{} d ago", m / (60 * 24)),
    }
}

/// The heading an ask goes under in the Answered list, by the local day
/// it left Waiting (AH124): Today, Yesterday, This week for the five days
/// before, then its month.
fn day_heading(at: &str, now: time::OffsetDateTime) -> String {
    use ahjo_app_kit::clock::local_day;
    match time::OffsetDateTime::parse(at, &time::format_description::well_known::Rfc3339) {
        Ok(at) => heading(local_day(at), local_day(now)),
        Err(_) => "Earlier".into(),
    }
}

fn heading(day: time::Date, today: time::Date) -> String {
    match (today - day).whole_days() {
        ..=0 => "Today".into(),
        1 => "Yesterday".into(),
        2..=6 => "This week".into(),
        _ => format!("{} {}", day.month(), day.year()),
    }
}

/// How long ago, for a list row, as the list is all about the past: the
/// age alone ("8 h"), so a narrow row keeps more of its count.
fn short_age(at: &str) -> String {
    let a = age(at);
    a.strip_suffix(" ago").map(str::to_string).unwrap_or(a)
}

/// `below` under the notices, which push it down.
fn with_notices(notices: Option<AnyElement>, below: AnyElement) -> AnyElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .children(notices)
        .child(div().flex_1().min_h_0().child(below))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{heading, verdict_words};
    use crate::model::{Answer, Ask};
    use time::{Date, Month};

    #[test]
    fn an_answer_given_in_a_chat_says_so() {
        let mut answer: Answer =
            serde_json::from_str(r#"{"verdict": "pick", "options": ["Oak"], "via": "ChatGPT"}"#)
                .unwrap();
        let said = |answer: &Answer| verdict_words(answer, &Ask::default());
        assert_eq!(said(&answer), "Chose Oak (on ChatGPT)");
        answer.via = None;
        assert_eq!(said(&answer), "Chose Oak");
    }

    #[test]
    fn what_he_decided_goes_under_its_day_then_its_month() {
        let day = |m, d| Date::from_calendar_date(2026, m, d).unwrap();
        let today = day(Month::December, 16);
        assert_eq!(heading(day(Month::December, 16), today), "Today");
        assert_eq!(heading(day(Month::December, 15), today), "Yesterday");
        assert_eq!(heading(day(Month::December, 14), today), "This week");
        assert_eq!(heading(day(Month::December, 10), today), "This week");
        assert_eq!(heading(day(Month::December, 9), today), "December 2026");
        assert_eq!(heading(day(Month::November, 30), today), "November 2026");
    }
}
