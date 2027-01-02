//! A step's panel on a run's board: who sits in each of its seats and what
//! its session shows now, a way to open the session or write to it, then
//! one attempt at a time, its newest first: what it came to, how it
//! worked (`step_columns`), and what each seat's agent did in it once its
//! session has closed (`run_read`).
use super::*;
use crate::store::run_state::{self, CardState};
use crate::store::seats::{self, Seat, State};
use crate::store::{attempts, words};
use ahjo_app_kit::frame::Status;
use ahjo_app_kit::popup::{self, OpensPopupOnClick};
use ahjo_app_kit::{
    Ask,
    theme::{FAMILY, Theme},
};
use ahjo_relays_contract::{Relay, StepAttempt};
use ahjo_terminals_contract::{
    SessionList,
    commands::{SessionRead, SessionSend},
    drawn::{Drawn, DrawnAt, SeatsDrawn, SessionsDrawn},
    sent,
};
use gpui::{ScrollHandle, SharedString};
use std::collections::BTreeMap;
use std::time::Duration;

/// How high a seat's screen stands in the panel; its newest lines show.
const SCREEN_H: f32 = 260.;
/// How soon a seat's screen is read again while its session is writing.
const READ_AGAIN: Duration = Duration::from_secs(1);

/// A live seat's session, as `(node, session id)`.
pub(super) type SeatKey = (String, String);

/// What a live seat's session showed when last read.
#[derive(Default)]
pub(super) struct SeatScreen {
    text: Option<Result<String, String>>,
    asking: bool,
    /// Something changed while a read was under way: read once more.
    again: bool,
    /// The session's activity as the Sessions page last heard it.
    marker: Option<(Option<bool>, Option<u64>)>,
    scroll: ScrollHandle,
}

/// The step's live seats: what the panel follows.
#[derive(Default)]
pub(super) struct SeatFollow {
    pub(super) screens: BTreeMap<SeatKey, SeatScreen>,
    pub(super) messages: BTreeMap<SeatKey, Entity<TextField>>,
}

impl RelaysPage {
    /// Hears the Sessions page's list, so an open seat's screen is read
    /// again when its session starts or stops writing.
    pub(super) fn watch_sessions(&mut self, cx: &mut Context<Self>) {
        // Before what changed is drawn, so a report always knows of it.
        cx.observe_self(|page, cx| page.publish_seats(cx)).detach();
        let Some(sessions) = self.host.model::<SessionList>(cx) else {
            return;
        };
        cx.observe(&sessions, |page, _, cx| page.follow_seats(false, cx))
            .detach();
        self.sessions = Some(sessions);
    }

    /// The relay the run shown carries out.
    pub(super) fn run_relay(&self) -> Option<&Relay> {
        self.run.frozen.as_ref().or(self.state.relay.as_ref())
    }

    /// The step whose panel is open on the run shown.
    pub(super) fn inspected_step(&self) -> Option<&str> {
        let id = self.run.inspect.as_deref()?;
        self.selected_run()?;
        self.run_relay()?
            .steps
            .iter()
            .any(|step| step.id == id)
            .then_some(id)
    }

    /// The live seats of the open step.
    fn live_seats(&self) -> Vec<Seat> {
        match (self.inspected_step(), self.selected_run()) {
            (Some(step), Some(run)) => seats::seats(run)
                .into_iter()
                .filter(|seat| seat.step == step && seat.state == State::Live)
                .collect(),
            _ => vec![],
        }
    }

    /// Follows the live seats of the open step: each screen is read now
    /// (`read`), or when its session's activity changed, and while it
    /// writes. Seats no longer live, or another card open, are let go.
    pub(super) fn follow_seats(&mut self, read: bool, cx: &mut Context<Self>) {
        let live = self.live_seats();
        let keys: Vec<SeatKey> = live
            .iter()
            .map(|seat| (seat.node.clone(), seat.session.clone()))
            .collect();
        self.read_conversations(cx);
        self.run.seats.screens.retain(|key, _| keys.contains(key));
        self.run.seats.messages.retain(|key, _| keys.contains(key));
        for (seat, key) in live.iter().zip(keys) {
            if !self.run.seats.messages.contains_key(&key) {
                let field = cx.new(|cx| TextField::new(cx, "Write to its session"));
                let to = key.clone();
                cx.subscribe(&field, move |page, _, event: &FieldEvent, cx| {
                    if matches!(event, FieldEvent::Submit) {
                        page.send_to_seat(&to, cx);
                    }
                })
                .detach();
                self.run.seats.messages.insert(key.clone(), field);
            }
            let marker = self.session_marker(&key, &seat.name, cx);
            let screen = self.run.seats.screens.entry(key.clone()).or_default();
            let changed = screen.marker != marker;
            screen.marker = marker;
            if read || changed || screen.text.is_none() {
                self.read_screen(key, cx);
            }
        }
    }

    /// Says whose screens the step's panel draws, for a report to name
    /// (ADR 0008).
    fn publish_seats(&mut self, cx: &mut Context<Self>) {
        let drawn = (self.live_seats().into_iter())
            .map(|seat| Drawn {
                at: DrawnAt::Panel(super::card_panel::CARD),
                name: self.called(&seat, cx),
                node: seat.node,
            })
            .collect();
        let seats = SeatsDrawn(SessionsDrawn {
            page: <Self as Page>::ID,
            drawn,
        });
        if let Err(e) = self.host.publish(seats, cx) {
            self.host.report(Status::failure(e.message), cx);
        }
    }

    /// What a seat's session is called now: it may have been renamed since
    /// its seat was made.
    fn called(&self, seat: &Seat, cx: &gpui::App) -> String {
        let list = self.sessions.as_ref().map(|list| list.read(cx));
        let listed = list.and_then(|l| {
            (l.sessions.iter()).find(|s| s.node == seat.node && s.id == seat.session)
        });
        listed.map_or_else(|| seat.name.clone(), |s| s.name.clone())
    }

    /// A session's activity as the Sessions page heard it.
    fn session_marker(
        &self,
        (node, id): &SeatKey,
        name: &str,
        cx: &gpui::App,
    ) -> Option<(Option<bool>, Option<u64>)> {
        let list = self.sessions.as_ref()?.read(cx);
        list.sessions
            .iter()
            .find(|s| &s.node == node && (&s.id == id || s.name == name))
            .map(|s| (s.active, s.last))
    }

    /// Reads what a seat's session shows now, from the node it runs on;
    /// again a moment later while the session is writing and its panel
    /// stays open.
    fn read_screen(&mut self, key: SeatKey, cx: &mut Context<Self>) {
        // Nothing is read for a panel no longer open.
        if self.inspected_step().is_none() {
            self.run.seats.screens.clear();
            return;
        }
        let Some(screen) = self.run.seats.screens.get_mut(&key) else {
            return;
        };
        if screen.asking {
            screen.again = true;
            return;
        }
        screen.asking = true;
        let asked = self.host.call(
            NodeId(key.0.clone()),
            SessionRead {
                session: key.1.clone(),
                pane: None,
                lines: None,
                all: None,
                cursor: None,
            },
            cx,
        );
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let writing = this
                .update(cx, |page, cx| {
                    let Some(screen) = page.run.seats.screens.get_mut(&key) else {
                        return false;
                    };
                    screen.asking = false;
                    screen.text = Some(result.map(|read| read.text).map_err(|error| error.message));
                    screen.scroll.scroll_to_bottom();
                    let again = std::mem::take(&mut screen.again);
                    let writing = matches!(screen.marker, Some((Some(true), _)));
                    cx.notify();
                    if again {
                        page.read_screen(key.clone(), cx);
                        return false;
                    }
                    writing
                })
                .unwrap_or(false);
            if writing {
                cx.background_executor().timer(READ_AGAIN).await;
                let _ = this.update(cx, |page, cx| page.read_screen(key, cx));
            }
        })
        .detach();
    }

    /// Writes the seat's message into its session, as Send does.
    fn send_to_seat(&mut self, key: &SeatKey, cx: &mut Context<Self>) {
        let is_it = |seat: &Seat| (&seat.node, &seat.session) == (&key.0, &key.1);
        let (Some(field), Some(seat)) = (
            self.run.seats.messages.get(key).cloned(),
            self.live_seats().into_iter().find(is_it),
        ) else {
            return;
        };
        let called = self.called(&seat, cx);
        let text = field.read(cx).text.trim().to_owned();
        if text.is_empty() {
            return;
        }
        let asked = self.host.call(
            NodeId(key.0.clone()),
            SessionSend {
                session: key.1.clone(),
                text: text.clone(),
                pane: None,
                enter: None,
                agent_only: Some(true),
                wait_for_draft: None,
                issue: None,
                created: None,
            },
            cx,
        );
        // It is on its way: what is written from here on is another message.
        field.update(cx, |field, cx| field.set("", false, cx));
        let key = key.clone();
        cx.spawn(async move |this, cx| {
            let result = asked.await;
            let _ = this.update(cx, |page, cx| match result {
                Ok(_) => {
                    page.may_be_there.remove(&(key.clone(), text));
                    page.read_screen(key, cx);
                }
                Err(error) => {
                    let message = (key, text.clone());
                    let already = page.may_be_there.contains(&message);
                    // Within reach whatever becomes of the field: it goes with
                    // its panel, and with its seat.
                    let copied = text.clone();
                    let mut status = Status::failure(sent::said(&called, &error, already)).other(
                        "Copy message",
                        move |_, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.clone()))
                        },
                    );
                    if already || sent::may_be_there(&error) {
                        // In the field, the next Enter would send it twice.
                        page.may_be_there.insert(message);
                        let host = page.host.clone();
                        status =
                            status.action("Open session", move |_, cx| reveal(&host, &seat, cx));
                    } else {
                        field.update(cx, |field, cx| {
                            // Before what was written since.
                            let back = match field.text.trim() {
                                "" => text,
                                since => format!("{text} {since}"),
                            };
                            field.set(&back, false, cx);
                        });
                    }
                    page.host.report(status, cx);
                }
            });
        })
        .detach();
    }

    /// The step's part of its panel in the run shown.
    pub(super) fn step_run_part(&self, t: &Theme, id: &str, cx: &mut Context<Self>) -> Option<Div> {
        let relay = self.run_relay()?;
        let step = relay.steps.iter().find(|step| step.id == id)?;
        let run = self.selected_run()?;
        let state = run_state::of_run(run).states.get(id).copied();
        let in_run = seats::seats(run);
        let mut part = div().flex().flex_col().gap(px(PAD));
        for seat in &step.seats {
            let sat = in_run
                .iter()
                .rev()
                .find(|s| s.step == id && s.seat == seat.id);
            part = part.child(self.seat_card(t, relay, seat, sat, state, cx));
        }
        part = part.child(self.attempts_log(t, id, cx));
        // A closed seat tells what its agent did in the attempt shown,
        // from its conversation.
        for seat in self.told_seats(id) {
            let who = step
                .seats
                .iter()
                .find(|s| s.id == seat)
                .filter(|_| step.seats.len() > 1)
                .map(|s| self.seat_name(s));
            part = part.child(self.seat_conversation(t, id, &seat, who, cx));
        }
        Some(part)
    }

    /// A seat as the panel names it: its agent, or its label for a plain
    /// agent.
    pub(super) fn seat_name(&self, seat: &ahjo_relays_contract::Seat) -> String {
        if seat.agent.trim().is_empty() {
            words::seat_label(seat).to_owned()
        } else {
            words::agent_name(&seat.agent)
        }
    }

    /// One seat: its agent with the harness's mark, what it runs on, and
    /// while its session lives, what it shows, Open session and a line to
    /// write to it.
    fn seat_card(
        &self,
        t: &Theme,
        relay: &Relay,
        seat: &ahjo_relays_contract::Seat,
        sat: Option<&Seat>,
        step: Option<CardState>,
        cx: &mut Context<Self>,
    ) -> Div {
        let agent = self
            .agents
            .as_ref()
            .and_then(|catalog| catalog.agents.iter().find(|a| a.id == seat.agent));
        let settings = seat.settings(agent);
        let name = self.seat_name(seat);
        let (word, colour) = match (sat.map(|s| s.state), step) {
            (None, _) => ("not started", t.dim),
            (Some(State::Live), Some(CardState::Running)) => ("working", t.running),
            (Some(State::Live), _) => ("session open", t.text2),
            (Some(State::Ended), _) => ("session closed", t.dim),
            (Some(State::Unavailable), _) => ("session gone", t.dim),
        };
        let id = seat.id.clone();
        let mut card = div()
            .debug_selector({
                let id = id.clone();
                move || format!("run-seat-{id}")
            })
            .flex()
            .flex_col()
            .gap(px(TAB_GAP))
            .p(px(PAD))
            .rounded(px(size::RADIUS))
            .border_1()
            .border_color(t.divider)
            .bg(t.raised)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(TAB_GAP))
                    .children(canvas::harness_mark(
                        settings.harness.as_str(),
                        t.text,
                        t.text2,
                        1.,
                    ))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(px(TAB_GAP))
                            .text_size(px(size::SMALL))
                            .text_color(colour)
                            .when(colour == t.running, |d| {
                                d.child(div().size(px(TAB_GAP)).rounded_full().bg(colour))
                            })
                            .child(word),
                    ),
            )
            .child(
                div()
                    .text_size(px(size::SMALL))
                    .text_color(t.text2)
                    .child(words::seat_line(seat, agent)),
            );
        if relay.steps.iter().any(|s| s.seats.len() > 1) && !seat.label.trim().is_empty() {
            card = card.child(
                div()
                    .text_size(px(size::SMALL))
                    .text_color(t.dim)
                    .child(seat.label.trim().to_owned()),
            );
        }
        let Some(sat) = sat.filter(|s| s.state == State::Live) else {
            return card;
        };
        let key = (sat.node.clone(), sat.session.clone());
        if let Some(screen) = self.run.seats.screens.get(&key) {
            card = card.child(screen_view(t, &id, screen));
        }
        let host = self.host.clone();
        let session = sat.clone();
        card = card.child(
            div().flex().child(
                kit::button(
                    t,
                    SharedString::from(format!("run-seat-open-{id}")),
                    "Open session",
                    Kind::Primary,
                )
                .debug_selector({
                    let id = id.clone();
                    move || format!("run-seat-open-{id}")
                })
                .tooltip(kit::tip(format!("Peek at {} here", sat.name)))
                .on_click(move |_, _, cx| reveal(&host, &session, cx)),
            ),
        );
        let Some(field) = self.run.seats.messages.get(&key) else {
            return card;
        };
        let to = key.clone();
        card.child(
            div()
                .flex()
                .items_center()
                .gap(px(TAB_GAP))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .debug_selector({
                            let id = id.clone();
                            move || format!("run-seat-message-{id}")
                        })
                        .child(field.clone()),
                )
                .child(
                    kit::button(
                        t,
                        SharedString::from(format!("run-seat-send-{id}")),
                        "Send",
                        Kind::Plain,
                    )
                    .debug_selector(move || format!("run-seat-send-{id}"))
                    .on_click(cx.listener(move |page, _, _, cx| page.send_to_seat(&to, cx))),
                ),
        )
    }

    /// What each attempt came to, newest first, and Compare when there
    /// are two to set side by side.
    fn attempts_log(&self, t: &Theme, id: &str, cx: &mut Context<Self>) -> Div {
        let mut log = div().flex().flex_col().gap(px(TAB_GAP));
        let Some(step) = self
            .run
            .attempts
            .as_ref()
            .and_then(|all| all.steps.iter().find(|step| step.step_id == id))
        else {
            return log;
        };
        let mut head = div()
            .flex()
            .items_center()
            .justify_between()
            .child(kit::label(t, "Attempts"));
        if step.attempts.len() > 1 {
            let step_id = id.to_owned();
            head = head.child(
                pane::act(t, "run-step-compare", "Compare")
                    .debug_selector(|| "run-step-compare".into())
                    .tooltip(kit::tip("Two attempts side by side"))
                    .on_popup_click(popup::to_page(
                        cx.entity().downgrade(),
                        move |page, spot, _, cx| {
                            page.run.pending_attempt = Some((step_id.clone(), true, None));
                            page.run.attempts_from = Some(spot);
                            page.attempts(cx);
                        },
                    )),
            );
        }
        log = log.child(head);
        let deciding = self.deciding();
        let now = time::OffsetDateTime::now_utc();
        let Some(shown) = self.shown_attempt(id, step) else {
            return log;
        };
        if step.attempts.len() > 1 {
            log = log.child(self.attempt_choice(t, id, step, shown.attempt, &deciding, cx));
        }
        log.child(self.attempt_entry(t, id, shown, &deciding, now, cx))
    }

    /// One attempt: how it ended and when, each gate's verdict and why,
    /// and what it made.
    fn attempt_entry(
        &self,
        t: &Theme,
        step: &str,
        attempt: &StepAttempt,
        deciding: &attempts::Deciding,
        now: time::OffsetDateTime,
        cx: &mut Context<Self>,
    ) -> Div {
        let outcome = attempts::outcome(attempt, deciding);
        let colour = match outcome {
            attempts::Outcome::Running | attempts::Outcome::Judging => t.running,
            attempts::Outcome::Fail => t.fail,
            attempts::Outcome::Pass | attempts::Outcome::Picked => t.pass,
            attempts::Outcome::Done => t.done,
            attempts::Outcome::Stopped => t.text2,
        };
        let number = attempt.attempt;
        let small = |words: String, colour| {
            div()
                .text_size(px(size::SMALL))
                .text_color(colour)
                .child(words)
        };
        let mut entry = div()
            .debug_selector(move || format!("run-attempt-{number}"))
            .flex()
            .flex_col()
            .gap(px(EDGE))
            .py(px(TAB_GAP))
            .border_t_1()
            .border_color(t.divider)
            .child(
                // The timing moves under the outcome when the panel is
                // too narrow for both.
                div()
                    .flex()
                    .flex_wrap()
                    .items_baseline()
                    .justify_between()
                    .gap_x(px(TAB_GAP))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(px(TAB_GAP))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(format!("Attempt {number}")),
                            )
                            .child(
                                div()
                                    .text_color(colour)
                                    .child(attempts::outcome_word(outcome)),
                            ),
                    )
                    .child(small(attempts::timing(attempt, now), t.dim)),
            );
        for seat in &attempt.seats {
            let (who, spent) = attempts::seat_lines(seat, &self.prices, attempt);
            entry = entry.child(small(who, t.text2));
            if let Some(spent) = spent {
                entry = entry.child(small(spent, t.dim));
            }
        }
        if attempt.seats.len() > 1
            && let Some(cost) = self.prices.attempt(attempt).words()
        {
            entry = entry.child(small(format!("Together: {cost}"), t.dim));
        }
        if let Some(reason) = &attempt.stop_reason {
            entry = entry.child(small(reason.text.clone(), t.text2));
        }
        if let Some(pick) = &attempt.picked {
            let by = attempts::picker_words(&pick.decided_by, |id| {
                self.run_relay()
                    .map(|m| m.card_name(id).to_owned())
                    .unwrap_or_else(|| id.to_owned())
            });
            entry = entry.child(small(format!("Picked as the best by {by}"), t.pass));
        }
        entry.child(self.attempt_columns(t, step, attempt, deciding, cx))
    }
}

/// Opens the seat's session in Peek over this page (desk AH138).
fn reveal(host: &Host, seat: &Seat, cx: &mut gpui::App) {
    let ask = Ask::Reveal {
        what: "session".into(),
        id: seat.session.clone(),
        node: Some(NodeId(seat.node.clone())),
        part: None,
        beside: true,
    };
    if let Err(error) = host.ask(ask, cx) {
        host.report(Status::failure(format!("Not shown: {}", error.message)), cx);
    }
}

/// What a live seat's session shows, in the terminal's own colours, its
/// newest lines in view.
fn screen_view(t: &Theme, seat: &str, screen: &SeatScreen) -> pane::Scroll {
    let selector = format!("run-seat-screen-{seat}");
    let body = match &screen.text {
        None => div().text_color(t.dim).child("Reading its screen…"),
        Some(Err(error)) => div()
            .text_color(t.error)
            .child(ahjo_app_kit::widgets::select::label(
                "screen-error",
                format!("Its screen did not read: {error}"),
            )),
        Some(Ok(text)) => {
            let mut lines = div().flex().flex_col();
            for line in text.trim_end().lines() {
                lines = lines.child(if line.trim().is_empty() {
                    div().h(px(size::SMALL)).into_any_element()
                } else {
                    // A terminal line keeps its shape: what is wider than
                    // the panel is cut, not wrapped.
                    div()
                        .whitespace_nowrap()
                        .overflow_hidden()
                        .child(line.trim_end().to_owned())
                        .into_any_element()
                });
            }
            lines
        }
    };
    pane::scroll(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .max_h(px(SCREEN_H))
        .track_scroll(&screen.scroll)
        .p(px(TAB_GAP))
        .rounded(px(size::RADIUS))
        .bg(t.term_bg)
        .text_color(t.term_fg)
        .font_family(FAMILY)
        .text_size(px(size::SMALL))
        .child(body)
}
