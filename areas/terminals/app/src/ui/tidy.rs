//! The one quiet offer to tidy up, at the top of the Sessions rail: ended
//! sessions still in windows, and sessions quiet a day or more. Its button
//! opens the list: the sessions that can end, selected, and those kept,
//! each with why. A click takes one out or puts it in, Shift+click selects
//! a range, the arrows move the list's cursor and Space flips the row it is
//! on; Kill, or Enter, asks before it kills what is selected. Who sends to
//! a session (scheduled prompts, running relays' seats), and whether the
//! notice of the issue it was started for is open, is read from every node when the list opens, not before. Waved away, the offer stays quiet
//! until something new joins (`store::tidy`).

use std::collections::BTreeSet;

use super::page::{Act, Terminals, now_ms};
use super::surface::{Surface, TIDY};
use crate::store::sessions::{HeldBy, Key, ago};
use crate::store::tidy::{self, Notice, Row, Scheduled, Seat, Senders, Tidy};
use crate::store::workspace::{Binding, TileState};
use crate::theme::{size, theme};
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::{self, OpensPopup, Spot};
use ahjo_app_kit::widgets::cursor::Step;
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::pane;
use ahjo_app_kit::widgets::pick::{Highlight, Pick, Rows};
use ahjo_core::NodeId;
use ahjo_issue_contract::commands::{IssueAnswer, ShowIssue};
use ahjo_relays_contract::run_commands::{RunList, RunShow};
use ahjo_scheduled_contract::commands::{ListedPrompt, ScheduledList};
use gpui::{
    AnyElement, Context, FocusHandle, KeyDownEvent, MouseButton, Window, div, prelude::*, px,
};

/// The codes that say there is no such issue to read.
const NO_ISSUE: &[&str] = &["area_off", "not_found", "no_store", "invalid_reference"];

/// The list while it is open.
#[derive(Default)]
pub struct TidyList {
    /// Which opening this is: a read answers only the opening that asked.
    pub opening: u64,
    /// Reads still on their way.
    pub reads: usize,
    /// Who sends to sessions, as read for this opening.
    pub senders: Senders,
    /// Reads that failed, in words, said at the list's head; their
    /// nodes' sessions are kept as not read.
    pub failed: Vec<String>,
    pub selection: tidy::Selection,
    /// The keyboard's row.
    pub lit: Highlight<String>,
    /// The list's keyboard, made when it first opens.
    pub focus: Option<FocusHandle>,
    /// Where Enter's confirm opens: against Kill, as next drawn.
    pub kill: popup::Opener,
}

impl Terminals {
    /// What the offer counts: sessions only live work keeps, before who
    /// sends to them is read.
    pub fn tidy(&self) -> Tidy {
        self.tidy_with(None)
    }

    /// The list: with who sends to sessions, once read.
    fn tidy_listed(&self) -> Tidy {
        self.tidy_with(Some(&self.tidy_list.senders))
    }

    fn tidy_with(&self, senders: Option<&Senders>) -> Tidy {
        let ended = |k: &Key| {
            matches!(
                self.fleet.tile(Some(&Binding {
                    key: k.clone(),
                    pane: None,
                })),
                TileState::Ended(_)
            ) && !self.restarting.contains(k)
        };
        let harnesses = |node: &str| -> Vec<String> {
            (self.fleet.get(node))
                .and_then(|c| c.launcher.as_ref())
                .map(|l| l.harnesses.iter().map(|h| h.command.clone()).collect())
                .unwrap_or_default()
        };
        tidy::find(
            &self.settings.workspace,
            ended,
            &self.fleet.all,
            now_ms(),
            harnesses,
            senders,
        )
    }

    /// Opens the list, and reads from every node which scheduled prompts
    /// send to its sessions and which running relays have seats, on any
    /// node.
    pub fn open_tidy(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let nodes: Vec<String> = (self.host.nodes(cx).into_iter()).map(|n| n.id.0).collect();
        let opening = self.tidy_list.opening + 1;
        let focus = (self.tidy_list.focus.take()).unwrap_or_else(|| cx.focus_handle());
        self.tidy_list = TidyList {
            opening,
            reads: 2 * nodes.len(),
            focus: Some(focus),
            ..Default::default()
        };
        for (node, issue) in self.issues_started_for() {
            self.tidy_list.reads += 1;
            self.read_notice(opening, node, issue, cx);
        }
        for node in nodes {
            self.read_scheduled(opening, node.clone(), cx);
            self.read_relays(opening, node, cx);
        }
        if self.tidy_list.reads == 0 {
            self.tidy_list.selection = self.tidy_listed().opening();
        }
        self.open(Surface::Tidy, window, cx);
    }

    /// The issues that quiet sessions were started for, each once with its
    /// node.
    fn issues_started_for(&self) -> BTreeSet<(String, String)> {
        let rows = self.tidy().rows;
        let quiet = rows.iter().filter_map(|row| self.fleet.session(&row.key));
        quiet
            .filter(|session| session.dedicated)
            .filter_map(|session| Some((session.node.clone(), session.issue.clone()?)))
            .collect()
    }

    fn read_notice(&mut self, opening: u64, node: String, issue: String, cx: &mut Context<Self>) {
        let read = ShowIssue {
            reference: issue.clone(),
            full: None,
            limit: None,
        };
        let task = self.host.call(NodeId(node.clone()), read, cx);
        cx.spawn(async move |page, cx| {
            let answer = task.await.and_then(IssueAnswer::whole);
            let _ = page.update(cx, |p, cx| {
                if opening != p.tidy_list.opening {
                    return;
                }
                match answer {
                    Ok(stands) => {
                        let labels = &stands.shown.item.labels;
                        if let Some(id) = ahjo_issue_contract::standing::notice(labels) {
                            let id = id.to_owned();
                            p.tidy_list.senders.notices.push(Notice { node, issue, id });
                        }
                    }
                    // An issue that is gone, or Issues off, has no notice.
                    Err(e) if NO_ISSUE.contains(&e.code.as_str()) => {}
                    Err(e) => {
                        p.tidy_unread(&format!("{issue} on {node}: {}", e.message), Some(&node))
                    }
                }
                p.tidy_read(cx);
            });
        })
        .detach();
    }

    fn read_scheduled(&mut self, opening: u64, node: String, cx: &mut Context<Self>) {
        let read = ScheduledList {
            full: None,
            reads: None,
        };
        let task = self.host.call(NodeId(node.clone()), read, cx);
        cx.spawn(async move |page, cx| {
            let answer = task.await;
            let _ = page.update(cx, |p, cx| {
                if opening != p.tidy_list.opening {
                    return;
                }
                match answer {
                    Ok(listed) => {
                        let prompts =
                            (listed.scheduled_prompts.into_iter()).filter_map(|l| match l {
                                ListedPrompt::Summary(s) if !s.paused && s.next_send.is_some() => {
                                    Some(s)
                                }
                                _ => None,
                            });
                        for s in prompts {
                            for session in s.sessions {
                                p.tidy_list.senders.scheduled.push(Scheduled {
                                    node: node.clone(),
                                    session,
                                    name: s.name.clone(),
                                });
                            }
                        }
                    }
                    // A node's prompts send only to its own sessions.
                    Err(e) => p.tidy_unread(
                        &format!("scheduled prompts on {node}: {}", e.message),
                        Some(&node),
                    ),
                }
                p.tidy_read(cx);
            });
        })
        .detach();
    }

    fn read_relays(&mut self, opening: u64, node: String, cx: &mut Context<Self>) {
        let read = RunList {
            from: Some(now_ms()),
            ..RunList::default()
        };
        let task = self.host.call(NodeId(node.clone()), read, cx);
        cx.spawn(async move |page, cx| {
            let answer = task.await;
            let _ = page.update(cx, |p, cx| {
                if opening != p.tidy_list.opening {
                    return;
                }
                match answer {
                    Ok(listed) => {
                        // One not read may be going, with seats on any node.
                        for run in listed.unread {
                            let what = format!("relay run {} on {node}: {}", run.run_id, run.why);
                            p.tidy_unread(&what, None);
                        }
                        for run in listed.runs.into_iter().filter(|r| !r.r#final) {
                            p.tidy_list.reads += 1;
                            p.read_seats(opening, node.clone(), run.run_id, run.relay_slug, cx);
                        }
                    }
                    // A relay's seats may be on any node.
                    Err(e) => p.tidy_unread(&format!("relays on {node}: {}", e.message), None),
                }
                p.tidy_read(cx);
            });
        })
        .detach();
    }

    fn read_seats(
        &mut self,
        opening: u64,
        node: String,
        run: String,
        relay: String,
        cx: &mut Context<Self>,
    ) {
        let read = RunShow {
            run: run.clone(),
            seats: true,
            ..Default::default()
        };
        let task = self.host.call(NodeId(node.clone()), read, cx);
        cx.spawn(async move |page, cx| {
            let answer = task.await;
            let _ = page.update(cx, |p, cx| {
                if opening != p.tidy_list.opening {
                    return;
                }
                match answer {
                    Ok(shown) => {
                        let seats = shown.seats.unwrap_or_default();
                        for seat in seats.into_iter().filter(|s| s.available) {
                            p.tidy_list.senders.seats.push(Seat {
                                node: seat.node,
                                session_id: seat.session_id,
                                relay: relay.clone(),
                            });
                        }
                    }
                    Err(e) => p.tidy_unread(
                        &format!("the seats of relay run {run} on {node}: {}", e.message),
                        None,
                    ),
                }
                p.tidy_read(cx);
            });
        })
        .detach();
    }

    /// A read failed: say so, and keep the sessions of `node`, or of every
    /// node when the sender may be on any, as not read.
    fn tidy_unread(&mut self, what: &str, node: Option<&str>) {
        log::warn!("tidy could not read {what}");
        self.tidy_list.failed.push(what.to_string());
        let nodes: Vec<String> = match node {
            Some(n) => vec![n.to_string()],
            None => self.fleet.all.iter().map(|s| s.node.clone()).collect(),
        };
        for n in nodes {
            if !self.tidy_list.senders.unread.contains(&n) {
                self.tidy_list.senders.unread.push(n);
            }
        }
    }

    /// One read came back; once all have, the list selects what can end.
    fn tidy_read(&mut self, cx: &mut Context<Self>) {
        self.tidy_list.reads = self.tidy_list.reads.saturating_sub(1);
        if self.tidy_list.reads == 0 {
            self.tidy_list.selection = self.tidy_listed().opening();
        }
        cx.notify();
    }

    /// A click, Shift+click or Space on row `key`.
    fn tidy_click(&mut self, key: &str, range: bool, cx: &mut Context<Self>) {
        if self.tidy_list.reads > 0 {
            return;
        }
        let tidy = self.tidy_listed();
        tidy.click(&mut self.tidy_list.selection, key, range);
        cx.notify();
    }

    /// The list's keys: the arrows, Page Up and Down, Home and End move
    /// its cursor, Space flips the row it is on (Shift+Space a range), and
    /// Enter asks to kill what is selected.
    fn tidy_key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) {
        let order = self.tidy_listed().selectable();
        let key = e.keystroke.key.as_str();
        let shift = e.keystroke.modifiers.shift;
        if let Some(step) = Step::of_key(key, 8) {
            self.tidy_list.lit.step(&order, step);
        } else if key == "space" {
            let Some(lit) = self.tidy_list.lit.lit_in(&order).cloned() else {
                return;
            };
            self.tidy_click(&lit, shift, cx);
        } else if key == "enter" {
            let (open, missed) = (self.me.clone(), self.me.clone());
            self.tidy_list.kill.when_drawn(
                cx,
                move |spot, _, cx| {
                    let _ = open.update(cx, |p, cx| p.confirm_tidy(spot, cx));
                },
                move |cx| {
                    let _ = missed.update(cx, |p, cx| {
                        p.report("No confirm: Kill was not drawn.", true, None);
                        cx.notify();
                    });
                },
            );
        } else {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Asks, beside Kill at `at`, before killing the selected sessions,
    /// naming them.
    fn confirm_tidy(&mut self, at: Spot, cx: &mut Context<Self>) {
        let asked = self.tidy_listed().to_end(&self.tidy_list.selection);
        if asked.is_empty() || self.tidy_list.reads > 0 {
            return;
        }
        let page = cx.entity().downgrade();
        let keys: Vec<Key> = asked.iter().map(|(key, _)| key.clone()).collect();
        let row = MenuRow::new(kill_words(keys.len()), move |_, cx| {
            let _ = page.update(cx, |p, cx| p.end_tidy(&asked, cx));
        })
        .hint(names(&keys));
        self.host.confirm(at, row, cx);
    }

    /// Kills the sessions the user was `asked` about and closes the list.
    /// One no longer selected, as it is now, is left alone and named.
    pub fn end_tidy(&mut self, asked: &[(Key, HeldBy)], cx: &mut Context<Self>) {
        let now = self.tidy_listed().to_end(&self.tidy_list.selection);
        let is_now = |(key, held): &(Key, HeldBy)| {
            (now.iter()).any(|(k, listed)| k == key && held.may_be(listed))
        };
        let (kill, left): (Vec<_>, Vec<_>) = asked.iter().cloned().partition(is_now);
        let left = left.into_iter();
        let left = left.map(|(key, _)| (key.name, "it changed meanwhile".into()));
        self.kill_sessions(&kill, left.collect(), true);
        self.host.close_layer(TIDY, cx);
    }

    /// The list's keyboard, for its layer.
    pub fn tidy_focus(&mut self, cx: &mut Context<Self>) -> FocusHandle {
        (self.tidy_list.focus)
            .get_or_insert_with(|| cx.focus_handle())
            .clone()
    }

    /// The offer, when there is something new to tidy.
    pub(super) fn render_tidy(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let tidy = self.tidy();
        if tidy.is_empty() || !tidy.news(&self.settings.tidy_seen) {
            return None;
        }
        let t = theme(cx).clone();
        Some(
            div()
                .id("tidy")
                .debug_selector(|| "tidy".into())
                .mx(px(8.))
                .mb(px(6.))
                .px(px(8.))
                .py(px(4.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(size::RADIUS))
                .border_1()
                .border_color(t.divider)
                .text_size(px(size::SMALL))
                .text_color(t.text2)
                .child(div().flex_1().min_w_0().child(tidy.line()))
                .child(
                    kit::button(&t, "tidy-open", "Tidy…", Kind::Quiet)
                        .debug_selector(|| "tidy-open".into())
                        .on_click(cx.listener(|s, _, window, cx| s.act(Act::OpenTidy, window, cx))),
                )
                .child(
                    kit::cross(&t, "tidy-later")
                        .tooltip(kit::tip("Not now: asks again when there is more"))
                        .on_click(
                            cx.listener(|s, _, window, cx| s.act(Act::TidyLater, window, cx)),
                        ),
                )
                .into_any_element(),
        )
    }

    /// The list's card: what can end, what is kept and why, and Kill.
    pub(super) fn render_tidy_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx).clone();
        let tidy = self.tidy_listed();
        let reading = self.tidy_list.reads > 0;
        let n = if reading {
            0
        } else {
            tidy.to_end(&self.tidy_list.selection).len()
        };
        let rows = self.tidy_list.lit.rows(
            "tidy-rows",
            cx,
            cx.listener(|p, pick: &Pick<String>, window, cx| match pick {
                Pick::Point(k) => {
                    if p.tidy_list.lit.point(k.clone()) {
                        cx.notify();
                    }
                }
                Pick::Take(k) | Pick::Act(k) => p.tidy_click(k, window.modifiers().shift, cx),
            }),
        );
        let mut body = rows.scroll().flex_1().pb(px(size::ROW_INSET));
        if reading {
            body = body.child(pane::empty(
                &t,
                "Reading who sends to these sessions…",
                None,
            ));
        } else {
            for (i, f) in self.tidy_list.failed.iter().enumerate() {
                body = body.child(
                    div()
                        .px(px(size::ROW_PAD))
                        .py(px(4.))
                        .text_size(px(size::SMALL))
                        .text_color(t.error)
                        .child(ahjo_app_kit::widgets::select::label(
                            ("unread", i),
                            format!("Could not read {f}."),
                        )),
                );
            }
            let can: Vec<&Row> = tidy.can_end().collect();
            let kept: Vec<&Row> = tidy.kept().collect();
            if !can.is_empty() {
                body = body.child(pane::section(&t, "Can end").px(px(size::ROW_PAD)));
                for r in can {
                    body = body.child(self.tidy_row(&tidy, &rows, r, cx));
                }
            }
            if !kept.is_empty() {
                body = body.child(pane::section(&t, "Kept").px(px(size::ROW_PAD)).pt(px(8.)));
                for r in kept {
                    body = body.child(self.tidy_row(&tidy, &rows, r, cx));
                }
            }
        }
        let mut foot = div()
            .flex_none()
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .px(px(size::HEAD_PAD))
            .py(px(8.))
            .border_t_1()
            .border_color(t.divider);
        if !tidy.ended.is_empty() {
            let ended = tidy.ended.clone();
            let words = match ended.len() {
                1 => "Clear 1 ended tag".to_string(),
                n => format!("Clear {n} ended tags"),
            };
            foot = foot.child(
                pane::act(&t, "tidy-clear", words)
                    .tooltip(kit::tip(format!(
                        "Takes {} out of their windows",
                        names(&ended)
                    )))
                    .on_click(cx.listener(move |s, _, window, cx| {
                        s.act(Act::ClearEnded(ended.clone()), window, cx)
                    })),
            );
        }
        foot = foot.child(div().flex_1());
        let mut kill = kit::button(&t, "tidy-end", kill_words(n), Kind::Primary)
            .debug_selector(|| "tidy-end".into())
            .child(self.tidy_list.kill.track());
        if n == 0 {
            kill = kill.opacity(ahjo_app_kit::theme::fade::IDLE);
        } else {
            kill = kill.on_popup(
                MouseButton::Left,
                popup::to_page(cx.entity().downgrade(), |p, at, _, cx| {
                    p.confirm_tidy(at, cx)
                }),
            );
        }
        let focus = self.tidy_focus(cx);
        div()
            .id("tidy-list")
            .debug_selector(|| "tidy-list".into())
            .track_focus(&focus)
            .on_key_down(cx.listener(|p, e: &KeyDownEvent, _, cx| p.tidy_key(e, cx)))
            .w(px(480.))
            .max_h(px(560.))
            .flex()
            .flex_col()
            .child(pane::head(&t).child(pane::title(&t, "Quiet a day or more")))
            .child(body)
            .child(foot.child(kill))
            .into_any_element()
    }

    fn tidy_row(
        &self,
        tidy: &Tidy,
        rows: &Rows<String>,
        r: &Row,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let t = theme(cx).clone();
        let text = r.key.text();
        let selected = tidy.selected(r, &self.tidy_list.selection);
        let lit = rows.is_lit(&text);
        let why = match &r.keep {
            Some(k) => k.words(),
            None => format!("quiet {}", ago(r.quiet)),
        };
        let id = format!("tidy-row-{text}");
        let row = if r.may_end() {
            pane::pick_row(&t, rows, text)
        } else {
            pane::row(&t, gpui::ElementId::Name(id.clone().into()), false).cursor_default()
        };
        row.debug_selector(move || id.clone())
            .when(selected && !lit, |d| d.bg(t.accent_light()))
            .when(selected, |d| d.text_color(t.text))
            .child(
                div()
                    .w(px(12.))
                    .flex_none()
                    .when(selected, |d| d.child("✓")),
            )
            .child(pane::cell(r.key.name.clone()))
            .child(pane::meta(&t, why, None))
            .into_any_element()
    }
}

/// The kill button's words, for `n` selected sessions.
fn kill_words(n: usize) -> String {
    match n {
        0 => "Kill sessions".to_string(),
        1 => "Kill 1 session".to_string(),
        n => format!("Kill {n} sessions"),
    }
}

/// The sessions, by name: the first five, and how many more.
fn names(keys: &[Key]) -> String {
    let shown: Vec<&str> = keys.iter().take(5).map(|k| k.name.as_str()).collect();
    match keys.len().saturating_sub(5) {
        0 => shown.join(", "),
        more => format!("{} and {more} more", shown.join(", ")),
    }
}
