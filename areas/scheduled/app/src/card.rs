//! The details card: an operation's details in a popup beside the send,
//! band or agenda line pressed (AH84 Q6), outlined while it is open. What
//! it is for, who does it, where, when, how it stands and what happened
//! each time; for a prompt, what can be done to it, each act with its
//! letter while the card has the keyboard. Long reading (files, a
//! session) opens in the panel, through the page that shows it.

use ahjo_app_kit::Ask;
use ahjo_app_kit::menu::MenuRow;
use ahjo_app_kit::popup::{self, CardAct, OpensPopup};
use ahjo_app_kit::theme::{Theme, size, theme};
use ahjo_app_kit::widgets::kit::{self, Kind};
use ahjo_app_kit::widgets::pane::{self, Col};
use ahjo_core::NodeId;
use ahjo_host_contract::{HostTimer, HostTimerScope};
use ahjo_scheduled_contract::late::Unsent;
use ahjo_scheduled_contract::{SUCCESS, ScheduledPrompt, SendEntry, Target, TargetSend, schedule};
use gpui::{AnyElement, App, Context, Div, MouseButton, SharedString, Window, div, prelude::*, px};
use jiff::Timestamp;

use crate::editor::{target_key, target_name};
use crate::form;
use crate::ops::{Band, Kind as OpKind, OperationKey, Ops, State};
use crate::page::{Act, FailureLog, Pressed, ScheduledPage, local};
use crate::tokens::*;
use crate::view::{kind_mark, state_colour, state_word};

/// What happened each time: when, how it went, what it came to.
const TIMES: [Col; 2] = [Col::fixed("When", SEND_WHEN_W), Col::fill("What happened")];

impl ScheduledPage {
    /// The card's operation, as the week shown has it.
    fn inspected(&self) -> Option<(OperationKey, std::rc::Rc<Ops>)> {
        let key = self.chosen.clone()?;
        let ops = self.readings.ops();
        ops.operation(&key)?;
        Some((key, ops))
    }

    /// The card's content: its head, the operation's details and, for a
    /// prompt, its acts. An operation gone from the week shown says so,
    /// and offers nothing to act on.
    pub(crate) fn card(&mut self, _: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx).clone();
        let Some((key, ops)) = self.inspected() else {
            return div()
                .w(px(CARD_W))
                .p(px(size::PAD))
                .debug_selector(|| "card-gone".into())
                .text_color(t.text2)
                .child("This operation is not in the week shown any more.")
                .into_any_element();
        };
        let op = ops.operation(&key).expect("inspected").clone();
        let head = div()
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .child(kind_mark(&t, key.kind, state_colour(&t, op.state), true))
            .child(
                div()
                    .debug_selector({
                        let s = format!("card-title-{}", op.name);
                        move || s
                    })
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(op.name.clone()),
            );
        let several = self.host.nodes(cx).len() > 1;
        // Why a prompt is held is said in full on a line of its own.
        let held = (key.kind == OpKind::Prompt)
            .then(|| self.readings.prompt(&key.node, &key.id))
            .flatten()
            .is_some_and(|p| !p.held.is_empty());
        let state = div()
            .flex()
            .items_center()
            .gap(px(size::HEAD_GAP))
            .text_color(state_colour(&t, op.state))
            .child(state_word(op.state));
        // How it stands, when that is news: a send still to come says so
        // under Next.
        let lines = div()
            .flex()
            .flex_col()
            .children(self.pressed_line(&t, &ops, &key))
            .when(op.state != State::Coming || !op.status.is_empty(), |d| {
                d.child(pane::line(
                    &t,
                    "State",
                    state.when(
                        !held && !op.status.is_empty() && op.status != state_word(op.state),
                        |d| {
                            d.child(
                                div()
                                    .text_color(t.text2)
                                    .child(ahjo_app_kit::widgets::select::words(op.status.clone())),
                            )
                        },
                    ),
                ))
            });
        let prompt = (key.kind == OpKind::Prompt)
            .then(|| self.readings.prompt(&key.node, &key.id).cloned())
            .flatten();
        let opens = (prompt.as_ref()).map_or(vec![], |p| self.open_acts(&key.node, p, cx));
        let body = match (&prompt, key.kind) {
            (Some(prompt), _) => self.prompt_body(&t, &key.node, prompt, lines, &opens, cx),
            (None, OpKind::Timer) => match self.readings.timer(&key.node, &key.id).cloned() {
                Some(timer) => self.timer_body(&t, &timer, &ops, &key, lines, cx),
                None => div(),
            },
            (None, OpKind::Prompt) => div(),
        };
        let node = several.then(|| {
            div()
                .text_color(t.text2)
                .child(format!("On {}", self.node_name(&key.node, cx)))
        });
        let body = div()
            .flex()
            .flex_col()
            .gap(px(CARD_GAP))
            .children(self.notices(&t))
            .children(node)
            .child(body);
        let (more, mut acts) = match &prompt {
            Some(p) => self.prompt_acts(&t, &key.node, p, cx),
            None => (None, vec![]),
        };
        acts.extend(opens.into_iter().flatten());
        popup::card(
            &t,
            "operation-card",
            &self.card_focus,
            head,
            body,
            more,
            acts,
        )
        .debug_selector(|| "operation-card".into())
        .w(px(CARD_W))
        .text_color(t.text)
        .into_any_element()
    }

    /// The pressed send's line, or the pressed day's for a band: the card
    /// is the prompt's or the timer's, opened from one of its times.
    fn pressed_line(&self, t: &Theme, ops: &Ops, key: &OperationKey) -> Option<Div> {
        match self.pressed? {
            Pressed::At(start) => {
                let o = ops
                    .occurrences
                    .iter()
                    .find(|o| o.key == *key && o.start == start)?;
                let name = match key.kind {
                    OpKind::Prompt => "This send",
                    OpKind::Timer => "This start",
                };
                // What happened, or would; its state alone where there are
                // no words for it.
                let what = if o.words.is_empty() {
                    state_word(o.state).to_string()
                } else {
                    o.words.clone()
                };
                let words = format!("{} · {what}", form::when(Some(o.start)));
                Some(pane::line(
                    t,
                    name,
                    div()
                        .debug_selector(|| "card-pressed".into())
                        .whitespace_normal()
                        .text_color(state_colour(t, o.state))
                        .child(ahjo_app_kit::widgets::select::words(words)),
                ))
            }
            Pressed::Day(from) => {
                let band = ops.bands_on(from).find(|b| b.key == *key)?;
                let day = from.to_zoned(local()).strftime("%a %-d %b").to_string();
                Some(pane::line(
                    t,
                    "This day",
                    div()
                        .debug_selector(|| "card-pressed".into())
                        .whitespace_normal()
                        .child(ahjo_app_kit::widgets::select::words(format!(
                            "{day} · {}",
                            band.words
                        ))),
                ))
            }
        }
    }

    /// A prompt's acts at the foot of its card: the rarer ones behind
    /// "⋯", then Send now (N), Pause or Resume (P), and Edit (E), the
    /// card's verb. The card runs each by its letter too.
    fn prompt_acts(
        &self,
        t: &Theme,
        node: &str,
        prompt: &ScheduledPrompt,
        cx: &mut Context<Self>,
    ) -> (Option<AnyElement>, Vec<CardAct>) {
        let busy = self.state.busy;
        let me = cx.entity().downgrade();
        let more = {
            let (node, prompt) = (node.to_string(), prompt.clone());
            kit::button(t, "prompt-more", "⋯", Kind::Quiet)
                .debug_selector(|| "prompt-more".into())
                .tooltip(kit::tip("Duplicate, Delete"))
                .on_popup(
                    MouseButton::Left,
                    self.host
                        .menu_from(cx.entity().downgrade(), move |page, _, cx| {
                            page.prompt_menu(&node, &prompt, cx)
                        }),
                )
                .into_any_element()
        };
        let act = |act: Act| {
            let (me, node, prompt) = (me.clone(), node.to_string(), prompt.clone());
            move |_: &mut Window, cx: &mut App| {
                let _ = me.update(cx, |page, cx| {
                    if !page.state.busy {
                        page.act(&node, &prompt, act, cx)
                    }
                });
            }
        };
        let (pause, word) = if prompt.paused {
            (Act::Resume, "Resume")
        } else {
            (Act::Pause, "Pause")
        };
        let edit = {
            let (me, node, id) = (me.clone(), node.to_string(), prompt.id.clone());
            move |window: &mut Window, cx: &mut App| {
                let _ = me.update(cx, |page, cx| {
                    page.open_where_card_stood(&node, &id, ScheduledPage::edit, window, cx)
                });
            }
        };
        let acts = vec![
            CardAct::new("prompt-send", "Send now", act(Act::Send))
                .key('n')
                .waiting(busy),
            CardAct::new(format!("prompt-pause-{}", prompt.paused), word, act(pause))
                .key('p')
                .waiting(busy),
            CardAct::new("prompt-edit", "Edit", edit)
                .key('e')
                .verb()
                .waiting(busy),
        ];
        (Some(more), acts)
    }

    /// For each kept send, newest first, an act for each session it
    /// reached: Open, to see what came of it there. The keyboard runs those
    /// of the send pressed, else of the newest that reached any: O where it
    /// reached one session, else a digit each.
    fn open_acts(
        &self,
        node: &str,
        prompt: &ScheduledPrompt,
        cx: &mut Context<Self>,
    ) -> Vec<Vec<CardAct>> {
        let went = |t: &TargetSend| t.status == SUCCESS && !t.pane.is_empty();
        let sends = prompt.recent_sends.iter().enumerate();
        let mut reaching = sends.clone().filter(|(_, s)| s.targets.iter().any(went));
        let is_pressed = |at| matches!(self.pressed, Some(Pressed::At(p)) if p == at);
        let keyed = (reaching.clone().find(|(_, s)| is_pressed(s.started_at)))
            .or_else(|| reaching.next())
            .map(|(i, _)| i);
        let me = cx.entity().downgrade();
        let of_send = |(i, send): (usize, &SendEntry)| {
            let reached: Vec<Target> = (send.targets.iter())
                .filter(|t| went(t))
                .map(|t| Target {
                    session_name: t.session_name.clone(),
                    unix_user: t.unix_user.clone(),
                })
                .collect();
            let one = reached.len() == 1;
            let act = |(n, target): (usize, &Target)| {
                let (me, node) = (me.clone(), node.to_string());
                let (id, send, label) = (prompt.id.clone(), send.id.clone(), target.label());
                let act = CardAct::new(
                    format!("send-open-{i}-{}", target_key(target)),
                    format!("Open {}", target_name(target)),
                    move |_, cx| {
                        let _ =
                            me.update(cx, |page, cx| page.open_sent(&node, &id, &send, &label, cx));
                    },
                )
                .in_body();
                let letter = match one {
                    true => Some('o'),
                    false => char::from_digit(n as u32 + 1, 10),
                };
                match letter.filter(|_| Some(i) == keyed) {
                    Some(letter) => act.key(letter),
                    None => act,
                }
            };
            reached.iter().enumerate().map(act).collect()
        };
        sends.map(of_send).collect()
    }

    /// What the "⋯" offers: the acts a prompt needs now and then.
    /// Duplicate opens the editor where the card stood.
    fn prompt_menu(
        &self,
        node: &str,
        prompt: &ScheduledPrompt,
        cx: &mut Context<Self>,
    ) -> Vec<MenuRow> {
        let page = cx.entity().downgrade();
        let (dup_node, dup) = (node.to_string(), prompt.id.clone());
        let duplicate = MenuRow::new("Duplicate", {
            let page = page.clone();
            move |window, cx| {
                let _ = page.update(cx, |p, cx| {
                    p.open_where_card_stood(&dup_node, &dup, ScheduledPage::duplicate, window, cx)
                });
            }
        })
        .key("d");
        let (del_node, del) = (node.to_string(), prompt.id.clone());
        let delete = MenuRow::new("Delete", move |_, cx| {
            let _ = page.update(cx, |p, cx| p.delete(&del_node, &del, cx));
        })
        .danger();
        vec![self.waits(duplicate), self.waits(delete)]
    }

    fn prompt_body(
        &self,
        t: &Theme,
        node: &str,
        prompt: &ScheduledPrompt,
        lines: Div,
        opens: &[Vec<CardAct>],
        cx: &mut Context<Self>,
    ) -> Div {
        let now = Timestamp::now();
        // The schedule as its node reads it: "Local" is the node's own
        // zone, as CHROTE writes it, and is named where it is not this
        // computer's.
        let zone = self.readings.node_zone(node);
        let when = match schedule::as_read_on(&prompt.schedule, zone) {
            None => format!(
                "{} · the time zone of its node, which does not say which",
                form::describe(&prompt.schedule)
            ),
            Some(s) if schedule::is_local(&s.timezone) || s.timezone == form::local_zone() => {
                form::describe(&s)
            }
            Some(s) => format!("{} · {}", form::describe(&s), s.timezone),
        };
        // The next send as it goes, and where it was moved from.
        let next = match prompt.next_send_on(zone, now) {
            Err(e) => format!("Its changed sends do not read: {e}"),
            Ok(Some(send)) if prompt.live() => {
                let mut next = format!(
                    "{} ({})",
                    form::when(Some(send.effective)),
                    form::countdown(Some(send.effective), now)
                );
                if send.nominal != send.effective {
                    next = format!("{next} · moved from {}", form::when(Some(send.nominal)));
                }
                next
            }
            _ if !prompt.held.is_empty() => "Not until it is let go".into(),
            _ if prompt.paused => "Not while paused".into(),
            _ if !prompt.enabled => "Not while off".into(),
            _ => "Nothing more: it has sent".into(),
        };
        let mut lines = lines
            .child(pane::line(
                t,
                "Sends to",
                self.sends_to(t, node, prompt, cx),
            ))
            .child(pane::line(
                t,
                "Schedule",
                div()
                    .debug_selector(|| "card-schedule".into())
                    .child(ahjo_app_kit::widgets::select::words(when)),
            ))
            .child(pane::line(
                t,
                "Next",
                div().child(ahjo_app_kit::widgets::select::words(next)),
            ));
        if !prompt.held.is_empty() {
            lines = lines.child(pane::line(
                t,
                "Held back",
                div()
                    .debug_selector(|| "card-held".into())
                    .text_color(t.needs)
                    .child(ahjo_app_kit::widgets::select::words(prompt.held.clone())),
            ));
        }
        let mut sends: Vec<(Timestamp, AnyElement)> = prompt
            .recent_sends
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let ok = r.status == SUCCESS;
                let mut result = form::result(&r.status, &r.message);
                let missed: Vec<&str> = r
                    .targets
                    .iter()
                    .filter(|x| x.status != SUCCESS)
                    .map(|x| x.session_name.as_str())
                    .collect();
                if !missed.is_empty() && missed.len() < r.targets.len() {
                    result = format!("{result} (missed {})", missed.join(", "));
                }
                if r.trigger == "manual" {
                    result = format!("{result} · Send now");
                }
                let late =
                    (prompt.late(&r.id)).map(|due| format!("late: due {}", form::when(Some(due))));
                // Newest first: 0 is the latest send.
                let selector = format!("prompt-history-{i}-{}", r.status);
                let row = time_row(
                    t,
                    form::when(Some(r.started_at)),
                    if ok { State::Done } else { State::Failed },
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .child(div().min_w_0().child(paths_text(
                            t,
                            format!("prompt-result-{i}"),
                            result,
                            node,
                            cx,
                        )))
                        .children(late.map(|late| {
                            div()
                                .debug_selector(move || format!("send-late-{i}"))
                                .ml(px(size::HEAD_GAP))
                                .text_color(t.text)
                                .child(ahjo_app_kit::widgets::select::words(late))
                        }))
                        // Together, beside what happened; below it where
                        // that is long.
                        .when(!opens[i].is_empty(), |d| {
                            let acts = opens[i].iter().map(|a| a.button(t));
                            d.child(div().flex().flex_wrap().min_w_0().children(acts))
                        }),
                )
                .debug_selector(move || selector);
                (r.started_at, row.into_any_element())
            })
            .collect();
        sends.extend(prompt.unsent().iter().filter_map(|u| unsent_row(t, u)));
        sends.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        let sends: Vec<AnyElement> = sends.into_iter().map(|(_, row)| row).collect();
        // What it says first, as the user wrote it; then to whom and when.
        div()
            .flex()
            .flex_col()
            .gap(px(CARD_GAP))
            .child(
                div()
                    .whitespace_normal()
                    .text_color(t.text)
                    .child(paths_text(
                        t,
                        "prompt-text",
                        prompt.prompt.clone(),
                        node,
                        cx,
                    )),
            )
            .child(lines)
            .child(history(t, "Sends, newest first", "Never sent yet.", sends))
    }

    fn timer_body(
        &self,
        t: &Theme,
        timer: &HostTimer,
        ops: &Ops,
        key: &OperationKey,
        lines: Div,
        cx: &mut Context<Self>,
    ) -> Div {
        let node = key.node.as_str();
        let when = |ms: Option<u64>| {
            form::when(ms.and_then(|ms| Timestamp::from_millisecond(ms as i64).ok()))
        };
        // As systemd gave them, Unix ms, for a test to tell one reading
        // from another.
        let word = |ms: Option<u64>| ms.map_or("none".to_string(), |ms| ms.to_string());
        let (next, last) = (word(timer.next), word(timer.last));
        let manager = match timer.scope {
            HostTimerScope::User => "The user's systemd",
            HostTimerScope::System => "The system's systemd",
        };
        let ask = Ask::Reveal {
            what: "service".into(),
            id: timer.service.clone(),
            node: Some(NodeId(node.to_string())),
            part: None,
            beside: false,
        };
        let host = self.host.clone();
        let service = div()
            .id(SharedString::from(format!(
                "timer-service-{}",
                timer.service
            )))
            .cursor_pointer()
            .hover(|d| d.underline())
            .tooltip(kit::tip("Show it in Processes"))
            .child(timer.service.clone())
            .on_click(move |_, _, cx| {
                let _ = host.ask(ask.clone(), cx);
            });
        let triggers = div()
            .flex()
            .flex_col()
            .children(timer.triggers.iter().map(|tr| div().child(tr.clone())));
        let lines = lines
            .child(pane::line(t, "Starts", service))
            .child(pane::line(
                t,
                "Run by",
                div().child(ahjo_app_kit::widgets::select::words(manager)),
            ))
            .child(pane::line(t, "Triggers", triggers))
            .child(pane::line(
                t,
                "Next",
                div()
                    .debug_selector(move || format!("timer-next-{next}"))
                    .child(when(timer.next)),
            ))
            .child(pane::line(
                t,
                "Last",
                div()
                    .debug_selector(move || format!("timer-last-{last}"))
                    .child(
                        match timer
                            .last
                            .and_then(|ms| Timestamp::from_millisecond(ms as i64).ok())
                        {
                            Some(last) => {
                                format!(
                                    "{} ({})",
                                    form::when(Some(last)),
                                    form::ago(last, Timestamp::now())
                                )
                            }
                            None => "Not since the machine started".into(),
                        },
                    ),
            ));
        // Newest first: each frequent day's counts above the times it
        // lists (its failures, the running one and its newest).
        let mut rows: Vec<(Timestamp, AnyElement)> = ops
            .occurrences
            .iter()
            .filter(|o| &o.key == key && o.state != State::Coming)
            .map(|o| {
                let row = time_row(t, form::when(Some(o.start)), o.state, o.words.clone());
                (o.start, row.into_any_element())
            })
            .collect();
        rows.extend(
            ops.bands
                .iter()
                .filter(|b| &b.key == key && b.done + b.failed > 0)
                .map(|b| (b.until, day_counts(t, b).into_any_element())),
        );
        rows.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        let times: Vec<AnyElement> = rows.into_iter().map(|(_, row)| row).collect();
        let empty = match &timer.journal_error {
            Some(_) => "What it did could not be read.",
            None => "Nothing yet this week.",
        };
        div()
            .flex()
            .flex_col()
            .gap(px(size::SECTION_GAP))
            .child(lines)
            .children(self.failure.as_ref().map(|f| failure_lines(t, f)))
            .when_some(timer.journal_error.clone(), |d, e| {
                d.child(
                    div()
                        .whitespace_normal()
                        .text_color(t.text2)
                        .child(format!("Its past could not be read from the journal: {e}")),
                )
            })
            .when(
                !timer.description.is_empty() || !timer.commands.is_empty(),
                |d| {
                    // Its description, and the command lines its service
                    // runs, as systemd gives them. Without a description of
                    // its own systemd gives the command there too.
                    let described = !timer.description.is_empty()
                        && !timer.commands.contains(&timer.description);
                    let commands = timer.commands.iter().enumerate().map(|(i, c)| {
                        div()
                            .debug_selector(move || format!("timer-command-{i}"))
                            .whitespace_normal()
                            .text_color(t.text2)
                            .child(paths_text(
                                t,
                                format!("timer-command-{i}"),
                                c.clone(),
                                node,
                                cx,
                            ))
                    });
                    d.child(
                        pane::section(t, "What it does")
                            .when(described, |s| {
                                s.child(div().whitespace_normal().child(timer.description.clone()))
                            })
                            .children(commands),
                    )
                },
            )
            .child(history(t, "This week, newest first", empty, times))
    }

    /// The prompt's sessions, each a link that shows it in Terminal; one
    /// not running, or running as another session than the prompt was made
    /// for, is said so.
    fn sends_to(&self, t: &Theme, node: &str, prompt: &ScheduledPrompt, cx: &App) -> Div {
        let mut out = div().flex().flex_wrap().gap(px(size::HEAD_GAP));
        // A node that lists no session at all may only not have been heard
        // yet: then nothing is said of any.
        let running = self.sessions_on(node, cx);
        for target in &prompt.targets {
            let now = running.iter().find(|s| s.target() == *target);
            // Whether a session of the name is the prompt's, the node says:
            // only it knows when tmux restarted, after which the session
            // that has the name is the one the next send goes to.
            let trouble = match now {
                _ if running.is_empty() => None,
                None => Some(("not running", "No session of this name is running")),
                Some(_) if prompt.replaced.contains(&target.label()) => Some((
                    "another session",
                    "The session this prompt was made for was closed or renamed, and another \
                     has its name now. Edit and save the prompt to send to it.",
                )),
                _ => None,
            };
            let ask = Ask::Reveal {
                what: "session".into(),
                id: target.session_name.clone(),
                node: Some(NodeId(node.to_string())),
                part: None,
                // In Peek over this page (desk AH138).
                beside: true,
            };
            let host = self.host.clone();
            out = out.child(
                div()
                    .id(SharedString::from(format!(
                        "sends-to-{}",
                        target_key(target)
                    )))
                    .cursor_pointer()
                    .text_color(t.text)
                    .hover(|d| d.underline())
                    .child(match trouble {
                        Some((said, _)) => format!("{} ({said})", target_name(target)),
                        None => target_name(target),
                    })
                    .map(|d| match trouble {
                        Some((_, tip)) => d.text_color(t.error).tooltip(kit::tip(tip)),
                        None => d.tooltip(kit::tip("Peek at it here")),
                    })
                    .on_click(move |_, _, cx| {
                        let _ = host.ask(ask.clone(), cx);
                    }),
            );
        }
        out
    }
}

/// One time it happened: when, and what it came to in its state's colour.
/// `text` with each path in it a link that opens it in Files in the
/// window's panel, at its line when it names one, on `node`, where the
/// prompt or timer lives.
fn paths_text(
    t: &Theme,
    id: impl Into<String>,
    text: String,
    node: &str,
    cx: &mut Context<ScheduledPage>,
) -> AnyElement {
    let id = id.into();
    let found = ahjo_app_kit::text::paths::find(&text);
    let links = found.iter().map(|f| f.range.clone()).collect();
    let me = cx.entity().downgrade();
    let node = node.to_string();
    let open = move |n: usize, _: &mut Window, cx: &mut App| {
        if let Some(path) = found.get(n) {
            let _ = me.update(cx, |page, cx| page.open_path(&node, path, cx));
        }
    };
    let text_id = SharedString::from(format!("{id}-text"));
    let drawn = kit::linked_text(t, text_id, text, links, t.accent, open);
    div()
        .debug_selector(move || id)
        .child(drawn)
        .into_any_element()
}

fn time_row(t: &Theme, when: String, state: State, words: impl IntoElement) -> Div {
    pane::table_row(
        t,
        &TIMES,
        vec![
            div()
                .flex()
                .items_center()
                .gap(px(size::HEAD_GAP))
                .child(kit::state_dot(state_colour(t, state)))
                .child(pane::cell(when))
                .into_any_element(),
            div()
                .min_w_0()
                .py(px(size::LABEL_BOTTOM))
                .whitespace_normal()
                .text_color(match state {
                    State::Failed => t.error,
                    State::Unsent => t.text,
                    _ => t.text2,
                })
                .child(words)
                .into_any_element(),
        ],
    )
}

/// Sends that came due and did not go, as one line of a prompt's history
/// at the newest of their times; none where an older node named no times.
fn unsent_row(t: &Theme, unsent: &Unsent) -> Option<(Timestamp, AnyElement)> {
    let (first, last) = (*unsent.due.first()?, *unsent.due.last()?);
    let day = |at: Timestamp| at.to_zoned(local()).strftime("%b %-d").to_string();
    let when = match unsent.count {
        1 => form::when(Some(last)),
        _ if day(first) == day(last) => day(last),
        2 => format!("{}, {}", day(first), day(last)),
        _ => format!("{} – {}", day(first), day(last)),
    };
    let words = match unsent.count {
        1 => "not sent".to_string(),
        n => format!("{n} not sent"),
    };
    let count = unsent.count;
    let row = time_row(t, when, State::Unsent, words)
        .debug_selector(move || format!("prompt-unsent-{count}"));
    Some((last, row.into_any_element()))
}

/// A frequent day's line in a timer's history: its day and how its times
/// went, saying where only the newest failures are listed below it.
fn day_counts(t: &Theme, band: &Band) -> Div {
    let mut words = vec![];
    if band.done > 0 {
        words.push(format!("{} done", band.done));
    }
    if band.failed > 0 {
        words.push(format!("{} failed", band.failed));
    }
    let mut words = words.join(" · ");
    if band.failed > band.failures_listed {
        words.push_str(&format!(", the newest {} listed", band.failures_listed));
    }
    let state = if band.failed > 0 {
        State::Failed
    } else {
        State::Done
    };
    let selector = format!(
        "timer-day-{}-done-{}-failed-{}-listed",
        band.done, band.failed, band.failures_listed
    );
    let day = band.from.to_zoned(local()).strftime("%b %-d, all day");
    time_row(t, day.to_string(), state, words).debug_selector(move || selector)
}

/// What a failure logged last, under when it started.
fn failure_lines(t: &Theme, failure: &FailureLog) -> Div {
    let started = Timestamp::from_millisecond(failure.start as i64).ok();
    let said = |words: String, selector: &'static str| {
        div()
            .debug_selector(move || selector.into())
            .whitespace_normal()
            .text_color(t.text2)
            .child(ahjo_app_kit::widgets::select::words(words))
    };
    let body = match &failure.lines {
        None => said("Reading its last lines…".into(), "failure-reading"),
        Some(Err(why)) => said(why.clone(), "failure-no-lines"),
        Some(Ok(lines)) if lines.is_empty() => said("It logged nothing.".into(), "failure-silent"),
        Some(Ok(lines)) => div()
            .debug_selector(|| "failure-lines".into())
            .p(px(size::ROW_PAD))
            .rounded(px(size::RADIUS))
            .border_1()
            .border_color(t.divider)
            .bg(t.bg)
            .text_size(px(size::SMALL))
            .whitespace_normal()
            .child(ahjo_app_kit::widgets::select::words(lines.join("\n"))),
    };
    pane::section(
        t,
        format!("Last lines of the failure, {}", form::when(started)),
    )
    .child(body)
}

/// An operation's times, newest first, or why there are none.
fn history(t: &Theme, title: &str, empty: &str, rows: Vec<AnyElement>) -> Div {
    let section = pane::section(t, title.to_string());
    if rows.is_empty() {
        section.child(div().text_color(t.dim).child(empty.to_string()))
    } else {
        section.child(pane::table(t, &TIMES, rows))
    }
}
