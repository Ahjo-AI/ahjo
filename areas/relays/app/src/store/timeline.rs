//! A finished run's timeline as the page lays it out: where each moment
//! stands across the track, with a long quiet stretch (a block nobody
//! resumed for hours) drawn short and broken, so the work beside it stays
//! readable; the clock times under it; and the one sentence that says
//! where the run's time went.
use super::words;
use ahjo_relays_contract::{RunTimeline, SpanEnd, SpanKind, TimelineSpan};
use time::OffsetDateTime;

/// A quiet stretch shorter than this share of the run is drawn to scale.
const QUIET_SHARE: f64 = 0.3;
/// Nor is one shorter than this, in milliseconds.
const QUIET_LEAST: u64 = 15 * 60 * 1000;
/// The share of the track a broken stretch takes, and all of them
/// together at most: wide enough to read what it was.
const BROKEN_WIDTH: f32 = 0.18;
const BROKEN_ALL: f32 = 0.36;
/// The least share of the track a tick's time has to itself.
const TICK_GAP: f32 = 0.07;
/// The most round times between the start and the end.
const MOST_TICKS: f32 = 7.;

/// A stretch of the run's time and the part of the track it takes.
#[derive(Clone, Debug, PartialEq)]
pub struct Piece {
    pub from: u64,
    pub until: u64,
    pub x0: f32,
    pub x1: f32,
    /// Drawn short: nothing worked in it.
    pub broken: bool,
}

/// Where each moment of a run stands across its track, 0 to 1.
#[derive(Clone, Debug)]
pub struct Scale {
    pub pieces: Vec<Piece>,
}

/// A clock time under the track.
#[derive(Clone, Debug, PartialEq)]
pub struct Tick {
    pub x: f32,
    pub label: String,
    /// Its time is written to its left: it has no room before the end.
    pub before: bool,
    /// The part of the track its time takes.
    room: (f32, f32),
}

/// Where a span starts and ends, in milliseconds; one still going ends `now`.
pub fn bounds(span: &TimelineSpan, now: u64) -> (u64, u64) {
    let until = if span.end == SpanEnd::Going {
        now
    } else {
        span.until_ms
    };
    (span.from_ms, until.max(span.from_ms))
}

impl Scale {
    /// The scale for `timeline`, from its start to its end (or `now`);
    /// none when no time of the run could be read.
    pub fn of(timeline: &RunTimeline, now: u64) -> Option<Self> {
        if timeline.started_at.is_empty() {
            return None;
        }
        let start = timeline.started_ms;
        let end = if timeline.ended_at.is_empty() {
            now
        } else {
            timeline.ended_ms
        }
        .max(start + 1);
        let total = end - start;
        // What worked, merged: the stretches between are quiet.
        let mut busy: Vec<(u64, u64)> = timeline
            .spans
            .iter()
            .filter(|span| span.kind == SpanKind::Work)
            .map(|span| bounds(span, end))
            .collect();
        busy.sort_unstable();
        let mut quiet = Vec::new();
        let mut reach = start;
        for (from, until) in busy {
            if from > reach {
                quiet.push((reach, from));
            }
            reach = reach.max(until);
        }
        if end > reach {
            quiet.push((reach, end));
        }
        let least = QUIET_LEAST.max((total as f64 * QUIET_SHARE) as u64);
        let broken: Vec<(u64, u64)> = quiet
            .into_iter()
            .filter(|(from, until)| until - from >= least)
            .collect();
        let broken_ms: u64 = broken.iter().map(|(from, until)| until - from).sum();
        let shown_ms = (total - broken_ms).max(1) as f32;
        let each = BROKEN_WIDTH.min(BROKEN_ALL / broken.len().max(1) as f32);
        let room = 1. - each * broken.len() as f32;
        let mut pieces = Vec::new();
        let mut at = start;
        let mut x = 0.;
        let plain = |from: u64, until: u64, x: &mut f32, pieces: &mut Vec<Piece>| {
            if until > from {
                let x1 = *x + room * (until - from) as f32 / shown_ms;
                pieces.push(Piece {
                    from,
                    until,
                    x0: *x,
                    x1,
                    broken: false,
                });
                *x = x1;
            }
        };
        for (from, until) in broken {
            plain(at, from, &mut x, &mut pieces);
            pieces.push(Piece {
                from,
                until,
                x0: x,
                x1: x + each,
                broken: true,
            });
            x += each;
            at = until;
        }
        plain(at, end, &mut x, &mut pieces);
        if let Some(last) = pieces.last_mut() {
            last.x1 = 1.;
        }
        Some(Self { pieces })
    }

    /// Where `at` stands across the track.
    pub fn x(&self, at: u64) -> f32 {
        let Some(first) = self.pieces.first() else {
            return 0.;
        };
        if at <= first.from {
            return 0.;
        }
        for piece in &self.pieces {
            if at <= piece.until {
                let share = (at - piece.from) as f32 / (piece.until - piece.from).max(1) as f32;
                return piece.x0 + (piece.x1 - piece.x0) * share;
            }
        }
        1.
    }

    /// Round clock times across the drawn-to-scale stretches, and the
    /// time each broken stretch ends at, as local `HH:MM`. A written time
    /// takes `label` of the track, and no two of them touch.
    pub fn ticks(&self, label: f32) -> Vec<Tick> {
        let label = label.clamp(TICK_GAP, 1.);
        let most = (1. / label).floor().min(MOST_TICKS) as u64;
        const STEPS: [u64; 12] = [1, 2, 5, 10, 15, 30, 60, 120, 180, 360, 720, 1440];
        let shown: u64 = self
            .pieces
            .iter()
            .filter(|p| !p.broken)
            .map(|p| p.until - p.from)
            .sum();
        let step = STEPS
            .iter()
            .map(|minutes| minutes * 60_000)
            .find(|step| shown / step <= most)
            .unwrap_or(1440 * 60_000);
        let offset = local_offset_ms(self.pieces.first().map_or(0, |p| p.from));
        let mut ticks: Vec<Tick> = Vec::new();
        let put = |at: u64, ticks: &mut Vec<Tick>, first: bool| {
            let x = self.x(at);
            let before = x + label > 1.;
            let room = if before {
                (x - label, x)
            } else {
                (x, x + label)
            };
            let touches = |t: &Tick| t.room.0 < room.1 && room.0 < t.room.1;
            if first {
                ticks.retain(|t| !touches(t));
            } else if ticks.iter().any(touches) {
                return;
            }
            ticks.push(Tick {
                x,
                label: clock(at),
                before,
                room,
            });
        };
        // The start and a broken stretch's end first: where the run began
        // and the jump in time are what to read.
        if let Some(first) = self.pieces.first() {
            put(first.from, &mut ticks, true);
        }
        for piece in self.pieces.iter().filter(|p| p.broken) {
            put(piece.until, &mut ticks, true);
        }
        for piece in self.pieces.iter().filter(|p| !p.broken) {
            let local = piece.from as i64 + offset;
            let mut at = ((local.div_euclid(step as i64) + 1) * step as i64 - offset) as u64;
            while at < piece.until {
                put(at, &mut ticks, false);
                at += step;
            }
        }
        ticks.sort_by(|a, b| a.x.total_cmp(&b.x));
        ticks
    }
}

/// `at` as a local clock time, `HH:MM`.
pub fn clock(at: u64) -> String {
    let Ok(utc) = OffsetDateTime::from_unix_timestamp_nanos(at as i128 * 1_000_000) else {
        return String::new();
    };
    let local = time::UtcOffset::local_offset_at(utc)
        .map(|offset| utc.to_offset(offset))
        .unwrap_or(utc);
    format!("{:02}:{:02}", local.hour(), local.minute())
}

fn local_offset_ms(at: u64) -> i64 {
    OffsetDateTime::from_unix_timestamp_nanos(at as i128 * 1_000_000)
        .ok()
        .and_then(|utc| time::UtcOffset::local_offset_at(utc).ok())
        .map_or(0, |offset| offset.whole_seconds() as i64 * 1000)
}

/// A span of milliseconds as the page writes durations: `22m 31s`.
pub fn span(ms: u64) -> String {
    words::span((ms / 1000) as i64)
}

/// Who resumed a block or stopped a run, in words: "you", "Ahjo as it
/// started again", "agent ahjo".
pub fn resumer(actor: &str) -> String {
    match actor {
        "ahjo:restart" => "Ahjo as it started again".into(),
        "ahjo:quota" => "Ahjo as the quota was back".into(),
        agent if agent.starts_with("agent:") => format!("agent {}", words::actor_label(agent)),
        other => words::actor_label(other),
    }
}

/// A block told in full, for the reader a click on it opens: its title,
/// then what blocked, when, why in its own words with every path it
/// names, and how it ended.
pub fn block_told(span: &TimelineSpan, name_of: &dyn Fn(&str) -> String) -> (String, String) {
    let cause = block_cause(span, name_of);
    let mut text = format!(
        "{} at {}; the run stood blocked {}.",
        capital(&cause),
        clock(span.from_ms),
        self::span(span.ms)
    );
    if !span.reason.is_empty() {
        text = format!("{text}\n\n{}", span.reason);
    }
    let ended = match span.end {
        SpanEnd::Done => format!(
            "{} resumed it at {}{}",
            capital(&resumer(&span.resumed_by)),
            clock(span.until_ms),
            if span.resume_reason.is_empty() {
                ".".to_owned()
            } else {
                format!(": {}", span.resume_reason)
            }
        ),
        SpanEnd::RunEnded => format!("The run ended at {} first.", clock(span.until_ms)),
        _ => "It waits for a resume.".into(),
    };
    text = format!("{text}\n\n{ended}");
    if !span.code.is_empty() {
        text = format!("{text}\n\nCode: {}", span.code);
    }
    (format!("Blocked · {}", self::span(span.ms)), text)
}

fn capital(words: &str) -> String {
    let mut chars = words.chars();
    chars
        .next()
        .map(|first| first.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// What a block was, by its code, as the middle of a sentence: "Ahjo
/// shut down", "the run blocked", or the step it stopped at.
pub fn block_cause(span: &TimelineSpan, name_of: &dyn Fn(&str) -> String) -> String {
    if span.code == "coordinator_shutdown" {
        return "Ahjo shut down".into();
    }
    if span.card_id.is_empty() {
        "the run blocked".into()
    } else {
        format!("{} stopped", name_of(&span.card_id))
    }
}

/// Where a run's time went, after "took 2h 50m": how long its steps
/// worked, and its longest block with why and who ended it, when a block
/// or a wait for the user took a minute or more. Empty otherwise.
pub fn time_went(timeline: &RunTimeline, name_of: &dyn Fn(&str) -> String) -> String {
    const MINUTE: u64 = 60_000;
    if timeline.blocked_ms < MINUTE && timeline.waited_ms < MINUTE {
        return String::new();
    }
    let mut parts = vec![format!("steps worked {}", span(timeline.worked_ms))];
    let blocks: Vec<&TimelineSpan> = timeline
        .spans
        .iter()
        .filter(|s| s.kind == SpanKind::Blocked && s.ms > 0)
        .collect();
    if timeline.blocked_ms >= MINUTE
        && let Some(longest) = blocks.iter().max_by_key(|s| s.ms)
    {
        let at = clock(longest.from_ms);
        let until = match longest.end {
            SpanEnd::Done => format!(", until {} resumed", resumer(&longest.resumed_by)),
            SpanEnd::RunEnded => ", until the run ended".into(),
            _ => String::new(),
        };
        let cause = block_cause(longest, name_of);
        parts.push(if blocks.len() > 1 {
            format!(
                "it stood blocked {} times, {} in all; the longest {} after {cause} at {at}{until}",
                blocks.len(),
                span(timeline.blocked_ms),
                span(longest.ms)
            )
        } else {
            format!(
                "it stood blocked {} after {cause} at {at}{until}",
                span(longest.ms)
            )
        });
    }
    if timeline.waited_ms >= MINUTE {
        parts.push(format!("gates waited {} for you", span(timeline.waited_ms)));
    }
    parts.join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_relays_contract::{SpanEnd, SpanKind};

    fn at(clock: &str) -> String {
        format!("2026-11-30T{clock}Z")
    }

    fn ms(at: &str) -> Option<u64> {
        words::parse_time(at).map(|at| (at.unix_timestamp_nanos() / 1_000_000) as u64)
    }

    fn span(kind: SpanKind, card: &str, from: &str, until: &str, end: SpanEnd) -> TimelineSpan {
        TimelineSpan::new(
            kind,
            card,
            1,
            (&at(from), ms(&at(from)).unwrap()),
            (&at(until), ms(&at(until)).unwrap()),
            end,
        )
    }

    /// Verified Change run_77cd…: 22 minutes of work, then 2 h 28 min
    /// blocked, then a second of work.
    fn shutdown_run() -> RunTimeline {
        let mut block = span(SpanKind::Blocked, "", "11:43:11", "14:11:01", SpanEnd::Done);
        block.code = "coordinator_shutdown".into();
        block.resumed_by = "user".into();
        RunTimeline {
            run_id: "run_a".into(),
            started_at: at("11:20:40"),
            started_ms: ms(&at("11:20:40")).unwrap(),
            ended_at: at("14:11:02"),
            ended_ms: ms(&at("14:11:02")).unwrap(),
            worked_ms: 1_351_000,
            blocked_ms: block.ms,
            waited_ms: 0,
            spans: vec![
                span(
                    SpanKind::Work,
                    "fmn_owner",
                    "11:20:41",
                    "11:43:11",
                    SpanEnd::Blocked,
                ),
                block,
                span(
                    SpanKind::Work,
                    "fmn_owner",
                    "14:11:01",
                    "14:11:02",
                    SpanEnd::Done,
                ),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn a_long_block_is_drawn_short_so_the_work_beside_it_reads() {
        let timeline = shutdown_run();
        let scale = Scale::of(&timeline, 0).unwrap();
        let broken: Vec<_> = scale.pieces.iter().filter(|p| p.broken).collect();
        assert_eq!(broken.len(), 1);
        assert_eq!(broken[0].from, ms(&at("11:43:11")).unwrap());
        assert_eq!(broken[0].until, ms(&at("14:11:01")).unwrap());
        // The 22 minutes of work take most of the track, the 2 h 28 min
        // block a sliver.
        let work_end = scale.x(ms(&at("11:43:11")).unwrap());
        assert!(work_end > 0.75, "work ends at {work_end}");
        assert_eq!(scale.x(ms(&at("11:20:40")).unwrap()), 0.);
        assert_eq!(scale.x(ms(&at("14:11:02")).unwrap()), 1.);
        // Moments keep their order across the break.
        let xs: Vec<f32> = ["11:30:00", "11:43:11", "12:30:00", "14:11:01", "14:11:02"]
            .iter()
            .map(|c| scale.x(ms(&at(c)).unwrap()))
            .collect();
        assert!(xs.windows(2).all(|w| w[0] <= w[1]), "{xs:?}");
        // The time after the break is a tick of its own, and round ticks
        // never crowd it.
        let ticks = scale.ticks(0.);
        assert!(ticks.iter().any(|t| t.label == clock(broken[0].until)));
        assert!(ticks.windows(2).all(|w| w[1].x - w[0].x >= TICK_GAP));
        assert!(ticks.len() >= 3, "{ticks:?}");
        // On a narrow track fewer times stand, and still none on another.
        for label in [0.1, 0.17, 0.3, 0.6] {
            let ticks = scale.ticks(label);
            assert!(!ticks.is_empty(), "{label}");
            for pair in ticks.windows(2) {
                assert!(pair[0].room.1 <= pair[1].room.0, "{label}: {pair:?}");
            }
        }
    }

    #[test]
    fn a_run_that_never_stood_still_long_is_drawn_to_scale() {
        let timeline = RunTimeline {
            run_id: "run_a".into(),
            started_at: at("10:00:00"),
            started_ms: ms(&at("10:00:00")).unwrap(),
            ended_at: at("10:20:00"),
            ended_ms: ms(&at("10:20:00")).unwrap(),
            spans: vec![
                span(SpanKind::Work, "a", "10:00:00", "10:08:00", SpanEnd::Done),
                span(SpanKind::Work, "b", "10:12:00", "10:20:00", SpanEnd::Done),
            ],
            ..Default::default()
        };
        let scale = Scale::of(&timeline, 0).unwrap();
        assert!(scale.pieces.iter().all(|p| !p.broken));
        assert!((scale.x(ms(&at("10:10:00")).unwrap()) - 0.5).abs() < 1e-4);
    }

    #[test]
    fn the_sentence_says_how_long_the_steps_worked_and_what_blocked_the_rest() {
        let name = |id: &str| id.to_owned();
        let words = time_went(&shutdown_run(), &name);
        assert_eq!(
            words,
            format!(
                "steps worked 22m 31s; it stood blocked 2h 27m after Ahjo shut down at {}, until you resumed",
                clock(ms(&at("11:43:11")).unwrap())
            )
        );
        // A run that never stood still says nothing more.
        let mut quick = shutdown_run();
        quick.blocked_ms = 30_000;
        assert_eq!(time_went(&quick, &name), "");
    }

    #[test]
    fn a_block_told_in_full_says_why_and_who_resumed_it() {
        let run = shutdown_run();
        let mut block = run.spans[1].clone();
        block.reason = "Ahjo shut down while the run was going".into();
        let (title, text) = block_told(&block, &|id: &str| id.to_owned());
        assert_eq!(title, "Blocked · 2h 27m");
        assert!(text.starts_with("Ahjo shut down at "), "{text}");
        assert!(text.contains("\n\nAhjo shut down while the run was going\n\nYou resumed it at "));
        assert!(text.ends_with("Code: coordinator_shutdown"));
    }
}
