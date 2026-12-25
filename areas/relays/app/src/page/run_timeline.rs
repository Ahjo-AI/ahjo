//! A finished run's timeline (DESIGN.md, Relays: "A finished run reads
//! back in full"): a lane for each step and gate in the order the run met
//! them, each attempt a bar from its start to its output, a gate's wait
//! for the user, and a lane for the run itself with its blocks until a
//! resume and its end. A long stretch where nothing worked is drawn short
//! and shaded. Every bar, moment and break says what it is on hover, and
//! a click opens what it is: the step's panel, the attempt in the attempts
//! view, a block or the run's end told in full in the reader.
use super::run::sentence;
use super::*;
use crate::store::timeline::{self, Scale};
use ahjo_app_kit::popup::{self, OpensPopupOnClick};
use ahjo_app_kit::theme::Theme;
use ahjo_relays_contract::{
    MarkKind, Relay, RunTimeline, SpanEnd, SpanKind, TimelineMark, TimelineSpan, TurnWait,
};
use gpui::{Hsla, SharedString, relative};
use std::collections::BTreeMap;

/// What a written time takes of the axis, its gaps included.
const TIME_W: f32 = 42.;
/// A lane's height, its bar's, and where the bar stands in it: a
/// moment's word sits above the bar, never on it.
const LANE: f32 = 50.;
const BAR: f32 = 20.;
const BAR_TOP: f32 = 24.;
/// A wait inside a turn: a band this high along the foot of its bar,
/// under the bar's words.
const TURN_WAIT: f32 = 4.;
/// The least share of the track between one moment's word and the next.
const WORD_GAP: f32 = 0.01;
/// Past this share of the track a moment's word stands left of its dot.
const LATE: f32 = 0.8;
/// About the share of the track a letter of a bar's words takes; a bar
/// shows the longest of its words that fits.
const LETTER: f32 = 0.011;
/// A bar's least width as a share of the track, so a second's work shows.
const LEAST: f32 = 0.006;
/// How strongly a bar's colour fills it, and a shaded break.
const FILL: f32 = 0.28;
const BREAK_SHADE: f32 = 0.5;

/// A span as a bar draws it: whether its step had several attempts,
/// whether it is its attempt's first piece, and the attempt's work in all.
struct Piece<'a> {
    span: &'a TimelineSpan,
    index: usize,
    several: bool,
    first: bool,
    worked: u64,
}

/// A wait inside a seat's turn (a heavy queue, a CI watch, a sleep or poll
/// loop) as a band along the foot of its attempt's work bar, in the
/// colour a wait for the user has, saying on hover what waited and for
/// how long.
fn turn_wait(
    t: &Theme,
    scale: &Scale,
    wait: &TurnWait,
    index: usize,
    relay: &Relay,
) -> gpui::Stateful<Div> {
    let (x0, x1) = (scale.x(wait.from_ms), scale.x(wait.until_ms));
    let width = (x1 - x0).max(LEAST);
    let took = timeline::span(wait.ms);
    let mut tip = format!(
        "{}, attempt {}: {} from {} to {}, {took}.",
        relay.card_name(&wait.card_id),
        wait.attempt,
        wait.said,
        timeline::clock(wait.from_ms),
        timeline::clock(wait.until_ms),
    );
    if !wait.command.is_empty() {
        tip = format!("{tip}\n{}", wait.command);
    }
    let selector = format!("timeline-turn-wait-{}-{}", wait.card_id, wait.attempt);
    div()
        .id((SharedString::from(selector.clone()), index))
        .debug_selector(move || selector.clone())
        .absolute()
        .top(px(BAR_TOP + BAR - TURN_WAIT - 1.))
        .h(px(TURN_WAIT))
        .left(relative(x0.min(1. - width)))
        .w(relative(width))
        .rounded(px(size::RADIUS_SMALL))
        .bg(t.needs)
        .tooltip(kit::tip(tip))
}

/// One lane: a step or gate, or the run itself (`card` empty).
struct Lane {
    card: String,
    spans: Vec<TimelineSpan>,
    marks: Vec<TimelineMark>,
}

impl RelaysPage {
    /// The timeline of `timeline` laid out by `scale`, lanes in `relay`'s
    /// order; or why it cannot be drawn.
    pub(super) fn run_timeline(
        &self,
        t: &Theme,
        timeline: &RunTimeline,
        scale: Option<&Scale>,
        relay: &Relay,
        cx: &mut Context<Self>,
    ) -> Div {
        let now = timeline.last_ms;
        let notice = |words: String| {
            div()
                .debug_selector(|| "run-timeline-unreadable".into())
                .text_size(px(size::SMALL))
                .text_color(t.error)
                .child(ahjo_app_kit::widgets::select::label("unreadable", words))
        };
        let Some(scale) = scale else {
            return notice(format!(
                "The run's times cannot be read: none of its {} ledger events has a time.",
                timeline.unreadable
            ));
        };
        let lanes = lanes(timeline, relay);
        let width = self.run.track_width.clone();
        // Not drawn yet, its width is not known: the next frame has it.
        let ticks = scale.ticks(TIME_W / width.get().max(1.));
        let attempts: BTreeMap<&str, i64> =
            timeline
                .spans
                .iter()
                .fold(BTreeMap::new(), |mut most, span| {
                    if span.kind == SpanKind::Work {
                        let n = most.entry(span.card_id.as_str()).or_insert(0);
                        *n = (*n).max(span.attempt);
                    }
                    most
                });
        let backdrop = |lane: Div| {
            let mut lane = lane.relative().flex_1().min_w_0().h_full();
            for piece in scale.pieces.iter().filter(|p| p.broken) {
                lane = lane.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(relative(piece.x0))
                        .w(relative(piece.x1 - piece.x0))
                        .bg(t.surface.opacity(BREAK_SHADE)),
                );
            }
            for tick in &ticks {
                lane = lane.child(
                    div()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left(relative(tick.x))
                        .w(px(1.))
                        .bg(t.divider),
                );
            }
            lane
        };
        // The clock under the lanes' heads.
        let mut axis = backdrop(div()).h(px(size::ROW)).child(
            gpui::canvas(
                move |track, window, cx| {
                    let now = f32::from(track.size.width);
                    if (width.replace(now) - now).abs() > 0.5 {
                        // A refresh while the frame is drawn does nothing.
                        window.defer(cx, |window, _| window.refresh());
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full(),
        );
        for (at, tick) in ticks.iter().enumerate() {
            let label = div()
                .debug_selector(move || format!("timeline-tick-{at}"))
                .absolute()
                .top_0()
                .text_size(px(size::TINY))
                .text_color(t.dim)
                .whitespace_nowrap()
                .child(tick.label.clone());
            axis = axis.child(if tick.before {
                label
                    .right(relative(1. - tick.x))
                    .pr(px(size::LABEL_BOTTOM))
            } else {
                label.left(relative(tick.x)).pl(px(size::LABEL_BOTTOM))
            });
        }
        for piece in scale.pieces.iter().filter(|p| p.broken) {
            let hidden = timeline::span(piece.until - piece.from);
            // What the quiet stretch was: the block in it, told in full.
            let block = timeline
                .spans
                .iter()
                .filter(|s| s.kind == SpanKind::Blocked)
                .filter(|s| s.from_ms < piece.until && s.until_ms > piece.from)
                .max_by_key(|s| s.ms)
                .map(|s| timeline::block_told(s, &|id| relay.card_name(id).to_owned()));
            let told = block.clone().unwrap_or_else(|| {
                (
                    format!("Nothing worked · {hidden}"),
                    format!(
                        "From {} to {} no step worked and the run was not blocked: it waited.",
                        timeline::clock(piece.from),
                        timeline::clock(piece.until)
                    ),
                )
            });
            let selector = format!("timeline-break-{}", piece.from);
            axis = axis.child(
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .cursor_pointer()
                    .on_click(cx.listener(move |page, _, _, cx| {
                        page.open_reader(told.0.clone(), told.1.clone(), String::new(), cx)
                    }))
                    .absolute()
                    .top_0()
                    .left(relative(piece.x0))
                    .w(relative(piece.x1 - piece.x0))
                    .flex()
                    .justify_center()
                    .text_size(px(size::TINY))
                    .text_color(t.dim)
                    .child("≈")
                    .tooltip(kit::tip(format!(
                        "{hidden} where nothing worked, drawn short. Click to read what it was."
                    ))),
            );
        }
        let mut out = div()
            .debug_selector(|| "run-timeline".into())
            .flex()
            .flex_col()
            // Fail loud: a time the node could not read is said, not hidden.
            .when(timeline.unreadable > 0, |out| {
                out.child(notice(format!(
                    "{} of the run's ledger events have no time that can be read; each is drawn at the event before it.",
                    timeline.unreadable
                )))
            })
            .child(
                div()
                    .flex()
                    .child(div().flex_none().w(px(size::NAME_COL)))
                    .child(axis),
            );
        for lane in lanes {
            let reached = !lane.spans.is_empty() || !lane.marks.is_empty();
            let head = self.timeline_head(t, &lane.card, relay, reached);
            let mut track = backdrop(div());
            if !reached {
                track = track.child(
                    div()
                        .absolute()
                        .top(px(BAR_TOP))
                        .left_0()
                        .pl(px(size::ROW_PAD))
                        .text_size(px(size::SMALL))
                        .text_color(t.dim)
                        .child("not reached"),
                );
            }
            let several = attempts.get(lane.card.as_str()).is_some_and(|n| *n > 1);
            // An attempt the run's blocks cut into pieces is named once,
            // on its longest piece, with all its work.
            let mut named = std::collections::BTreeSet::new();
            for (index, span) in lane.spans.iter().enumerate() {
                let longest = lane
                    .spans
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.kind == span.kind && s.attempt == span.attempt)
                    .max_by_key(|(i, s)| (s.ms, std::cmp::Reverse(*i)))
                    .map(|(i, _)| i);
                let first = longest == Some(index) && named.insert((span.kind as u8, span.attempt));
                let worked: u64 = lane
                    .spans
                    .iter()
                    .filter(|s| s.kind == span.kind && s.attempt == span.attempt)
                    .map(|s| s.ms)
                    .sum();
                let piece = Piece {
                    span,
                    index,
                    several,
                    first,
                    worked,
                };
                track = track.child(self.bar(t, scale, piece, relay, now, cx));
            }
            // A wait inside a turn, as a band along its work bar's foot in the
            // colour of waiting.
            for (index, wait) in (timeline.turn_waits.iter().enumerate())
                .filter(|(_, wait)| wait.card_id == lane.card)
            {
                track = track.child(turn_wait(t, scale, wait, index, relay));
            }
            // A moment's word shows where the next one leaves it room,
            // the latest first: how it ended matters most.
            let mut worded = vec![false; lane.marks.len()];
            let mut room_until = f32::INFINITY;
            for (index, mark) in lane.marks.iter().enumerate().rev() {
                if mark.kind == MarkKind::Answered {
                    continue;
                }
                let x = scale.x(mark.at_ms);
                let long = moment_word(mark).chars().count() as f32 * LETTER;
                let (from, until) = if x > LATE {
                    (x - long, x)
                } else {
                    (x, x + long)
                };
                if until + WORD_GAP <= room_until {
                    worded[index] = true;
                    room_until = from;
                }
            }
            for (index, mark) in lane.marks.iter().enumerate() {
                if let Some(dot) = self.moment(t, scale, mark, index, worded[index], relay, cx) {
                    track = track.child(dot);
                }
            }
            let selector = format!("timeline-lane-{}", lane.card);
            out = out.child(
                div()
                    .debug_selector(move || selector.clone())
                    .flex()
                    .h(px(LANE))
                    .child(head)
                    .child(track),
            );
        }
        out
    }

    /// A lane's head: the step's name and who did it, or the run's.
    fn timeline_head(&self, t: &Theme, card: &str, relay: &Relay, reached: bool) -> Div {
        let (name, who) = if card.is_empty() {
            ("The run".to_owned(), "Ahjo".to_owned())
        } else {
            (relay.card_name(card).to_owned(), self.step_who(relay, card))
        };
        div()
            .flex_none()
            .w(px(size::NAME_COL))
            .pr(px(size::ROW_PAD))
            .flex()
            .flex_col()
            .justify_center()
            .min_w_0()
            .child(
                div()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .text_color(if reached { t.text } else { t.dim })
                    .child(name),
            )
            .when(!who.is_empty(), |d| {
                d.child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(size::SMALL))
                        .text_color(t.dim)
                        .child(who),
                )
            })
    }

    /// One span as a bar, saying what it is and opening it on a click.
    fn bar(
        &self,
        t: &Theme,
        scale: &Scale,
        piece: Piece,
        relay: &Relay,
        now: u64,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<Div> {
        let Piece {
            span,
            index,
            several,
            first,
            worked,
        } = piece;
        let (from, until) = timeline::bounds(span, now);
        let (x0, x1) = (scale.x(from), scale.x(until));
        let width = (x1 - x0).max(LEAST);
        let name_of = |id: &str| relay.card_name(id).to_owned();
        let took = timeline::span(span.ms);
        let at = |ms: u64| timeline::clock(ms);
        let (colour, label, tip) = match span.kind {
            SpanKind::Work => {
                let attempt = format!("attempt {}", span.attempt);
                let how = match span.end {
                    SpanEnd::Done => "gave its output".to_owned(),
                    SpanEnd::Failed => "failed".to_owned(),
                    SpanEnd::Blocked => "worked until the run blocked".to_owned(),
                    SpanEnd::Replaced => "was followed by another attempt".to_owned(),
                    SpanEnd::RunEnded => "was cut off when the run ended".to_owned(),
                    SpanEnd::Going => "is working".to_owned(),
                };
                let all = timeline::span(worked);
                let label = match (several, first) {
                    (true, true) => vec![format!("{attempt} · {all}"), attempt.clone()],
                    (false, true) => vec![all],
                    (_, false) => vec![took.clone()],
                };
                let open = if several {
                    "Click to see this attempt among the others"
                } else {
                    "Click to open the step"
                };
                (
                    if span.end == SpanEnd::Failed {
                        t.error
                    } else {
                        t.chart
                    },
                    label,
                    format!(
                        "{}, {attempt}: {} to {}, {took}; it {how}. {open}.",
                        name_of(&span.card_id),
                        at(from),
                        at(until)
                    ),
                )
            }
            SpanKind::WaitForUser => (
                t.needs,
                vec![format!("waited for you · {took}"), took.clone()],
                format!(
                    "{} waited for you from {} to {}, {took}. Click to open the gate.",
                    name_of(&span.card_id),
                    at(from),
                    at(until)
                ),
            ),
            SpanKind::Blocked => {
                let cause = timeline::block_cause(span, &name_of);
                let mut tip = format!(
                    "{} at {}; blocked {took}.",
                    sentence(&cause).trim_end_matches('.'),
                    at(from)
                );
                if !span.reason.is_empty() {
                    let reason =
                        crate::store::words::clamp_paths(&span.reason, span.paths.as_ref()).0;
                    tip = format!("{tip}\n{reason}");
                }
                tip.push_str("\nClick to read why and who resumed it.");
                (
                    t.needs,
                    vec![format!("blocked · {took}"), took.clone()],
                    tip,
                )
            }
        };
        let selector = format!(
            "timeline-{}-{}-{}",
            match span.kind {
                SpanKind::Work => "work",
                SpanKind::WaitForUser => "wait",
                SpanKind::Blocked => "blocked",
            },
            if span.card_id.is_empty() {
                "run"
            } else {
                &span.card_id
            },
            span.attempt
        );
        let card = span.card_id.clone();
        let attempt = span.attempt;
        let kind = span.kind;
        let told = (kind == SpanKind::Blocked).then(|| timeline::block_told(span, &name_of));
        let bar = div()
            .id((SharedString::from(selector.clone()), index))
            .debug_selector(move || selector.clone())
            .absolute()
            .top(px(BAR_TOP))
            .h(px(BAR))
            .left(relative(x0.min(1. - width)))
            .w(relative(width))
            .px(px(size::LABEL_BOTTOM))
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap()
            .rounded(px(size::RADIUS_SMALL))
            .border_1()
            .text_size(px(size::SMALL))
            .tooltip(kit::tip(tip))
            // The longest of its words that fits; none on a sliver, whose
            // tip says them.
            .children(
                label
                    .into_iter()
                    .find(|words| words.chars().count() as f32 * LETTER <= width),
            );
        // Work is drawn solid, in the chart's colour; a wait is a light
        // fill of its own colour, so the eye tells working from waiting.
        let bar = if span.kind == SpanKind::Work && span.end != SpanEnd::Failed {
            bar.border_color(colour)
                .bg(colour)
                .text_color(t.bg)
                .hover(|s| s.border_color(t.text))
        } else {
            bar.border_color(colour.opacity(0.8))
                .bg(colour.opacity(FILL))
                .text_color(t.text)
                .hover(move |s| s.bg(colour.opacity(FILL * 2.)).border_color(colour))
        };
        let step = relay.steps.iter().any(|s| s.id == card);
        bar.cursor_pointer().on_popup_click(popup::to_page(
            cx.entity().downgrade(),
            move |page, spot, _, cx| {
                if let Some((title, text)) = &told {
                    page.open_reader(title.clone(), text.clone(), String::new(), cx);
                } else if several && step {
                    page.show_step_attempt(&card, Some(attempt), spot, cx);
                } else {
                    page.open_run_card(&card, cx);
                }
            },
        ))
    }

    /// One moment as a dot with its word beside it: a verdict, a problem,
    /// a brief sent again, the run's end.
    #[allow(clippy::too_many_arguments)]
    fn moment(
        &self,
        t: &Theme,
        scale: &Scale,
        mark: &TimelineMark,
        index: usize,
        worded: bool,
        relay: &Relay,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<Div>> {
        if mark.kind == MarkKind::Answered {
            return None;
        }
        let x = scale.x(mark.at_ms);
        let clock = timeline::clock(mark.at_ms);
        let detail = |lead: String| {
            if mark.detail.is_empty() {
                lead
            } else {
                let detail = crate::store::words::clamp_paths(&mark.detail, mark.paths.as_ref()).0;
                format!("{lead}\n{detail}")
            }
        };
        let word = moment_word(mark);
        let (colour, tip): (Hsla, String) = match mark.kind {
            MarkKind::Verdict => {
                let colour = if mark.status == "pass" {
                    t.pass
                } else {
                    t.fail
                };
                let what = match (mark.judged.as_str(), mark.attempt) {
                    ("", 0) => "it".to_owned(),
                    ("", n) => format!("attempt {n}"),
                    (step, n) => format!("{}'s attempt {n}", relay.card_name(step)),
                };
                (
                    colour,
                    detail(format!(
                        "{} {word} {what} at {clock}. Click to see that attempt.",
                        relay.card_name(&mark.card_id)
                    )),
                )
            }
            MarkKind::Problem => (
                t.error,
                detail(format!(
                    "{} stopped at {clock}.",
                    relay.card_name(&mark.card_id)
                )),
            ),
            MarkKind::SentAgain => (
                t.error,
                format!("Its agent had answered, and was sent its brief again at {clock}."),
            ),
            MarkKind::Ended => {
                let colour = match mark.status.as_str() {
                    "succeeded" | "picked" => t.done,
                    "failed" => t.error,
                    _ => t.text2,
                };
                (
                    colour,
                    detail(format!(
                        "{} at {clock}. Click to read how it ended.",
                        sentence(if word.is_empty() { "done" } else { &word })
                    )),
                )
            }
            // An agent's answer shows as its attempt's end.
            MarkKind::Answered => return None,
        };
        // What a click opens: the attempt a verdict judged, the run's end
        // told in full, or the step.
        let open: Open = match mark.kind {
            MarkKind::Verdict if relay.steps.iter().any(|s| s.id == mark.judged) => {
                Open::Attempt(mark.judged.clone(), mark.attempt)
            }
            MarkKind::Ended => Open::Read(ended_told(mark)),
            _ if mark.card_id.is_empty() => Open::Read((
                sentence(&word),
                format!("{} at {clock}.\n\n{}", sentence(&word), mark.detail),
            )),
            _ => Open::Card(mark.card_id.clone()),
        };
        let selector = format!("timeline-mark-{}-{}", mark.card_id, word);
        // Near the end the word goes to the dot's left.
        let late = x > LATE;
        let dot = div()
            .flex_none()
            .size(px(size::DOT + 2.))
            .rounded_full()
            .bg(colour);
        // The word above the bar, the dot on the bar's line.
        let words = div()
            .h(px(BAR_TOP))
            .flex()
            .items_center()
            .when(!worded || word.is_empty(), |d| d.invisible())
            .text_size(px(size::SMALL))
            .text_color(colour)
            .whitespace_nowrap()
            .child(word);
        let dot = div().h(px(BAR)).flex().items_center().child(dot);
        let moment = div()
            .id((SharedString::from(selector.clone()), index))
            .debug_selector(move || selector.clone())
            .absolute()
            .top_0()
            .flex()
            .flex_col()
            .child(words)
            .child(dot)
            .tooltip(kit::tip(tip));
        let moment = if late {
            moment
                .items_end()
                .right(relative(1. - x))
                .mr(px(-(size::DOT + 2.) / 2.))
        } else {
            moment
                .items_start()
                .left(relative(x))
                .ml(px(-(size::DOT + 2.) / 2.))
        };
        Some(moment.cursor_pointer().on_popup_click(popup::to_page(
            cx.entity().downgrade(),
            move |page, spot, _, cx| match &open {
                Open::Attempt(step, attempt) => {
                    page.show_step_attempt(step, Some(*attempt), spot, cx)
                }
                Open::Read((title, text)) => {
                    page.open_reader(title.clone(), text.clone(), String::new(), cx)
                }
                Open::Card(card) => page.open_run_card(card, cx),
            },
        )))
    }
}

/// What a click on a moment opens.
enum Open {
    Attempt(String, i64),
    Read((String, String)),
    Card(String),
}

/// The run's end told in full, for the reader: how and when it ended, who
/// ended it and why.
fn ended_told(mark: &TimelineMark) -> (String, String) {
    let how = match mark.status.as_str() {
        "succeeded" => "Done".to_owned(),
        "picked" => "Done with a picked attempt".to_owned(),
        "failed" => "Failed".to_owned(),
        "canceled" => format!("Stopped by {}", timeline::resumer(&mark.actor)),
        other => sentence(other),
    };
    let mut text = format!("{how} at {}.", timeline::clock(mark.at_ms));
    if !mark.detail.is_empty() {
        text = format!("{text}\n\n{}", mark.detail);
    }
    (format!("The run's end · {how}"), text)
}

/// The lanes in the order the run meets them: each step, a gate's judges
/// before the gate; then anything the relay no longer names; then the
/// run's own lane when it blocked or ended.
fn lanes(timeline: &RunTimeline, relay: &Relay) -> Vec<Lane> {
    let mut order: Vec<String> = Vec::new();
    for step in flow::build(relay).sections.iter().flat_map(|s| &s.steps) {
        if let flow::FlowStepKind::Gate { judges, .. } = &step.kind {
            order.extend(judges.iter().cloned());
        }
        order.push(step.id.clone());
    }
    let seen = timeline
        .spans
        .iter()
        .map(|s| &s.card_id)
        .chain(timeline.marks.iter().map(|m| &m.card_id))
        .filter(|id| !id.is_empty());
    for id in seen {
        if !order.contains(id) {
            order.push(id.clone());
        }
    }
    let mut seen_ids = std::collections::BTreeSet::new();
    order.retain(|id| seen_ids.insert(id.clone()));
    let mut lanes: Vec<Lane> = order
        .into_iter()
        .map(|card| Lane {
            spans: timeline
                .spans
                .iter()
                .filter(|s| s.kind != SpanKind::Blocked && s.card_id == card)
                .cloned()
                .collect(),
            marks: timeline
                .marks
                .iter()
                .filter(|m| m.card_id == card)
                .cloned()
                .collect(),
            card,
        })
        .collect();
    let run = Lane {
        card: String::new(),
        spans: timeline
            .spans
            .iter()
            .filter(|s| s.kind == SpanKind::Blocked)
            .cloned()
            .collect(),
        marks: timeline
            .marks
            .iter()
            .filter(|m| m.card_id.is_empty())
            .cloned()
            .collect(),
    };
    if !run.spans.is_empty() || !run.marks.is_empty() {
        lanes.push(run);
    }
    lanes
}

/// The word a moment carries beside its dot. A done run's dot says it
/// alone; the sentence above the timeline says when.
fn moment_word(mark: &TimelineMark) -> String {
    match mark.kind {
        MarkKind::Verdict if mark.status == "pass" => "passed".into(),
        MarkKind::Verdict => "sent back".into(),
        MarkKind::Problem => "stopped".into(),
        MarkKind::SentAgain => "sent its brief again".into(),
        MarkKind::Ended => match mark.status.as_str() {
            "succeeded" | "picked" => String::new(),
            "canceled" => format!("stopped by {}", timeline::resumer(&mark.actor)),
            other => other.to_owned(),
        },
        MarkKind::Answered => String::new(),
    }
}
