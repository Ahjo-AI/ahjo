//! Agent events, as CHROTE has them: a harness's own hooks report that its
//! agent finished a turn or needs the user, and the node keeps the last
//! report per session until someone looks at it (docs/protocol.md, Agent
//! events). Codex's hook tells only of finished turns, so its questions are
//! reported from the screen ([`asking`]); nothing else here reads one.
//!
//! A launch asked to notify installs the hooks ([`hooks`]); each runs
//! `ahjo hook`, which posts to [`routes`] with the session's hub id and
//! the event in the address. The node keeps the report in memory: a restart forgets,
//! which is what a notice should do. A report is dropped with its session.
//!
//! With the report of a finished turn the agent's whole answer is kept, for
//! a program that keeps nothing above its screen, as Codex does
//! (ahjo-xc4x): in memory too, until the next turn or the session's end, and
//! the oldest go first when all together pass [`MAX_ANSWERS`].

pub mod asking;
pub mod hooks;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use ahjo_core::Error;
use ahjo_node_kit::Failure;
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::post;
use serde::Deserialize;
use serde_json::Value;

use crate::hub::Hub;
use ahjo_term::engine::SessionInfo;

/// The most a summary says: a hint for a toast, not a transcript.
const SUMMARY_CHARS: usize = 200;

/// The most bytes of whole answers kept, of all sessions together.
const MAX_ANSWERS: usize = 4 * 1024 * 1024;

/// What a report says of itself when its payload is over [`MAX_PAYLOAD`].
const TOO_LONG: &str =
    "The agent's message is too long to be read whole here; its screen has the end.";

/// The most of a hook's payload that is read.
pub use ahjo_node_kit::hook::MAX_PAYLOAD;

/// The path hooks post to.
pub const PATH: &str = "/api/agent/event";

/// What a hook reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The agent finished a turn.
    Finished,
    /// The agent waits on the user: a permission, or idle input.
    NeedsInput,
}

impl Kind {
    pub fn parse(word: &str) -> Option<Kind> {
        match word {
            "finished" => Some(Kind::Finished),
            "needs-input" => Some(Kind::NeedsInput),
            _ => None,
        }
    }

    pub fn word(self) -> &'static str {
        match self {
            Kind::Finished => "finished",
            Kind::NeedsInput => "needs-input",
        }
    }
}

/// A session's last report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: Kind,
    /// When the node heard it, in milliseconds since the Unix epoch.
    pub at: u64,
    /// What the agent said, cut short; may be empty.
    pub summary: String,
    /// Someone has looked at the session since.
    pub seen: bool,
}

/// Where a report leaves the agent's turn.
pub enum Turn {
    /// It goes on: its last answer stays.
    GoesOn,
    /// It ended, with this whole answer if there is one to keep. The one
    /// before is over either way.
    Ended(Option<String>),
}

/// An agent's whole last answer.
#[derive(Clone)]
pub struct Answer {
    pub text: Arc<str>,
    /// When its report was heard, in milliseconds since the Unix epoch.
    pub at: u64,
    /// The agent was seen at rest since: its hook runs while the turn is
    /// still ending, so only after this is work a new turn.
    is_settled: bool,
}

/// The last report of every session that has made one.
#[derive(Default)]
pub struct Events {
    by_session: Mutex<HashMap<String, Event>>,
    answers: Mutex<HashMap<String, Answer>>,
}

impl Events {
    /// Replaces the session's last report. A new one is unseen, whatever
    /// became of the one before: it is news again. Its `at` is later than
    /// the one before's, even within a millisecond, so it names the report.
    pub fn record(&self, session: &str, kind: Kind, summary: String, turn: Turn) {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let mut map = self.by_session.lock().unwrap();
        let at = map.get(session).map_or(now, |e| now.max(e.at + 1));
        map.insert(
            session.to_owned(),
            Event {
                kind,
                at,
                summary,
                seen: false,
            },
        );
        if let Turn::Ended(answer) = turn {
            self.keep(session, at, answer);
        }
    }

    /// Keeps `answer` in place of the session's last, and as many others as
    /// [`MAX_ANSWERS`] has room for, the newest first.
    fn keep(&self, session: &str, at: u64, answer: Option<String>) {
        let mut answers = self.answers.lock().unwrap();
        answers.remove(session);
        let Some(text) = answer else { return };
        let answer = Answer {
            text: text.into(),
            at,
            is_settled: false,
        };
        answers.insert(session.to_owned(), answer);
        while answers.values().map(|a| a.text.len()).sum::<usize>() > MAX_ANSWERS {
            let oldest = answers.iter().min_by_key(|(_, answer)| answer.at);
            let Some(oldest) = oldest.map(|(id, _)| id.clone()) else {
                return;
            };
            answers.remove(&oldest);
        }
    }

    /// The session's whole last answer, if it is kept.
    pub fn answer(&self, session: &str) -> Option<Answer> {
        self.answers.lock().unwrap().get(session).cloned()
    }

    /// The session's agent was sent something after its answer heard at
    /// `at`, which is over; one it has given since stays.
    pub fn new_turn(&self, session: &str, at: u64) {
        let mut answers = self.answers.lock().unwrap();
        if answers.get(session).is_some_and(|answer| answer.at == at) {
            answers.remove(session);
        }
    }

    /// The session's agent was seen at work or at rest: work after rest is a
    /// new turn, whoever started it.
    pub fn observed(&self, session: &str, is_working: bool) {
        let mut answers = self.answers.lock().unwrap();
        let Some(answer) = answers.get_mut(session) else {
            return;
        };
        if !is_working {
            answer.is_settled = true;
        } else if answer.is_settled {
            answers.remove(session);
        }
    }

    /// Marks the session's report heard at `at` seen; a newer one stays
    /// news. True if that changed anything.
    pub fn seen(&self, session: &str, at: u64) -> bool {
        let mut map = self.by_session.lock().unwrap();
        match map.get_mut(session) {
            Some(event) if !event.seen && event.at == at => {
                event.seen = true;
                true
            }
            _ => false,
        }
    }

    /// The reports of these sessions, forgetting those of sessions gone: the
    /// list is where the live set is known, so this is where the store is
    /// kept to it.
    pub fn of(&self, sessions: &[SessionInfo]) -> HashMap<String, Event> {
        let mut map = self.by_session.lock().unwrap();
        let is_live = |id: &String| sessions.iter().any(|s| &s.id == id);
        map.retain(|id, _| is_live(id));
        self.answers.lock().unwrap().retain(|id, _| is_live(id));
        map.clone()
    }
}

/// The one message a hook's payload carries, as plain one-line text, cut to
/// [`SUMMARY_CHARS`]. Claude Code's Notification says `message`; its Stop and
/// Codex's notify carry the last assistant message.
pub fn summary(payload: &[u8]) -> String {
    let keys = [
        "message",
        "last-assistant-message",
        "last_assistant_message",
    ];
    one_line(&text_of(payload, &keys).unwrap_or_default())
}

/// `text` as plain one-line text, cut to [`SUMMARY_CHARS`].
fn one_line(text: &str) -> String {
    let mut out = String::new();
    for word in text.split_whitespace() {
        if !out.is_empty() {
            out.push(' ');
        }
        out.extend(word.chars().filter(|c| !c.is_control()));
    }
    match out.char_indices().nth(SUMMARY_CHARS) {
        Some((cut, _)) => format!("{}…", &out[..cut]),
        None => out,
    }
}

/// The whole answer a finished turn's payload carries, as the agent wrote it
/// but for control characters other than its line breaks and tabs.
fn answer(payload: &[u8]) -> Option<String> {
    let text = text_of(
        payload,
        &["last-assistant-message", "last_assistant_message"],
    )?;
    let is_kept = |c: &char| !c.is_control() || matches!(c, '\n' | '\t');
    let text: String = text.chars().filter(is_kept).collect();
    (!text.trim().is_empty()).then_some(text)
}

/// The text under the first of `keys` that the payload has.
fn text_of(payload: &[u8], keys: &[&str]) -> Option<String> {
    let doc = serde_json::from_slice::<Value>(payload).ok()?;
    let text = keys.iter().find_map(|key| doc.get(key)?.as_str());
    text.map(str::to_owned)
}

/// Whether a payload reports Codex's side task that names the thread, not
/// the user's turn: its last message is only `{"title": …}`. Codex
/// notifies for it just after the real turn, which it would otherwise
/// replace, with a second report the user did not ask for.
fn names_the_thread(payload: &[u8]) -> bool {
    serde_json::from_slice::<Value>(payload)
        .ok()
        .and_then(|doc| {
            let text = doc.get("last-assistant-message")?.as_str()?.to_owned();
            let inner = serde_json::from_str::<Value>(&text).ok()?;
            let fields = inner.as_object()?;
            Some(fields.len() == 1 && fields.contains_key("title"))
        })
        .unwrap_or(false)
}

/// Whether a needs-input payload is only Claude Code's reminder that it
/// has sat idle at its prompt (`idle_prompt`, "Claude is waiting for your
/// input"): no question, and its finished report already said so. Told as
/// a question it would outrank real ones.
fn only_idle(payload: &[u8]) -> bool {
    serde_json::from_slice::<Value>(payload)
        .ok()
        .is_some_and(|doc| {
            doc.get("notification_type").and_then(Value::as_str) == Some("idle_prompt")
                || doc
                    .get("message")
                    .and_then(Value::as_str)
                    .is_some_and(|m| m.trim() == "Claude is waiting for your input")
        })
}

#[derive(Deserialize)]
struct Report {
    session: String,
    event: String,
}

/// `POST /api/agent/event?session=<hub id>&event=finished|needs-input`, the
/// hook's payload as the body.
pub fn routes(hub: Arc<Hub>) -> Router {
    Router::new().route(PATH, post(report)).with_state(hub)
}

async fn report(
    State(hub): State<Arc<Hub>>,
    Query(report): Query<Report>,
    body: Bytes,
) -> Result<StatusCode, Failure> {
    let Some(kind) = Kind::parse(&report.event) else {
        return Err(Failure(
            StatusCode::BAD_REQUEST,
            Error::new("bad_event", "event is finished or needs-input"),
        ));
    };
    // Cut, it says nothing: the report still does.
    let (summary, answer) = if body.len() > MAX_PAYLOAD {
        (TOO_LONG.to_owned(), None)
    } else if names_the_thread(&body) || (kind == Kind::NeedsInput && only_idle(&body)) {
        return Ok(StatusCode::NO_CONTENT);
    } else {
        (summary(&body), answer(&body))
    };
    let (kind, summary, turn) = match kind {
        Kind::NeedsInput => (kind, summary, Turn::GoesOn),
        Kind::Finished => match asking::in_turn(&hub, &report.session).await {
            Some(question) => (Kind::NeedsInput, one_line(&question), Turn::Ended(answer)),
            None => (kind, summary, Turn::Ended(answer)),
        },
    };
    match hub.record_event(&report.session, kind, summary, turn) {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(error) => Err(Failure(
            StatusCode::NOT_FOUND,
            Error::new("unknown_session", format!("{error:#}")),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_idle_reminder_is_no_question() {
        assert!(only_idle(
            br#"{"message":"Claude is waiting for your input","notification_type":"idle_prompt"}"#
        ));
        assert!(only_idle(
            br#"{"message":"Claude is waiting for your input"}"#
        ));
        assert!(!only_idle(
            br#"{"message":"Claude needs your permission to use Bash","notification_type":"permission_prompt"}"#
        ));
    }

    #[test]
    fn codexs_thread_title_is_no_report() {
        // As Codex 0.167 notifies just after a turn that answered "ok".
        let title = br#"{"type":"agent-turn-complete","client":"codex-tui","last-assistant-message":"{\"title\":\"Reply with ok\"}"}"#;
        assert!(names_the_thread(title));
        let turn = br#"{"type":"agent-turn-complete","last-assistant-message":"ok"}"#;
        assert!(!names_the_thread(turn));
        let json_answer = br#"{"last-assistant-message":"{\"title\":\"x\",\"body\":\"y\"}"}"#;
        assert!(!names_the_thread(json_answer));
        assert!(!names_the_thread(
            br#"{"message":"Claude needs your permission"}"#
        ));
    }

    #[test]
    fn a_summary_is_the_payloads_message_on_one_line_cut_short() {
        assert_eq!(
            summary(br#"{"message":"Claude needs\nyour  permission"}"#),
            "Claude needs your permission"
        );
        assert_eq!(
            summary(br#"{"type":"agent-turn-complete","last-assistant-message":"Done."}"#),
            "Done."
        );
        assert_eq!(summary(b"not json"), "");
        assert_eq!(summary(br#"{"session_id":"x"}"#), "");
        let long = format!(r#"{{"message":"{}"}}"#, "é".repeat(300));
        let cut = summary(long.as_bytes());
        assert_eq!(cut.chars().count(), SUMMARY_CHARS + 1);
        assert!(cut.ends_with('…'));
    }

    #[test]
    fn a_report_is_news_until_seen_and_goes_with_its_session() {
        let events = Events::default();
        let live = |ids: &[&str]| -> Vec<SessionInfo> {
            ids.iter()
                .map(|id| SessionInfo {
                    id: (*id).into(),
                    name: String::new(),
                    panes: vec![],
                    seat: None,
                    facts: None,
                    counted: None,
                    activity: Default::default(),
                    waiting: vec![],
                    user: None,
                    is_silent: false,
                })
                .collect()
        };
        events.record("$1", Kind::Finished, "Done.".into(), Turn::Ended(None));
        let first = events.of(&live(&["$1"]))["$1"].at;
        assert!(events.seen("$1", first));
        assert!(!events.seen("$1", first), "seen once");
        events.record("$1", Kind::NeedsInput, String::new(), Turn::GoesOn);
        let second = events.of(&live(&["$1"]))["$1"].at;
        assert!(
            second > first,
            "a report within the millisecond is still later"
        );
        assert!(
            !events.seen("$1", first),
            "seeing the old report leaves the new one news"
        );
        let now = events.of(&live(&["$1", "$2"]));
        assert_eq!(now["$1"].kind, Kind::NeedsInput);
        assert!(!now["$1"].seen, "a new report is news again");
        assert!(events.of(&live(&["$2"])).is_empty());
        assert!(
            events.of(&live(&["$1"])).is_empty(),
            "forgotten, not hidden"
        );
    }

    #[test]
    fn an_answer_ends_with_a_new_turn_and_not_with_the_one_it_ends() {
        let events = Events::default();
        let finish = |session: &str, text: &str| {
            events.record(
                session,
                Kind::Finished,
                String::new(),
                Turn::Ended(Some(text.into())),
            );
        };
        let text = || events.answer("$1").map(|answer| answer.text.to_string());
        finish("$1", "one");
        // The hook runs before the agent stops.
        events.observed("$1", true);
        assert_eq!(text().as_deref(), Some("one"));
        events.observed("$1", false);
        assert_eq!(text().as_deref(), Some("one"));
        events.observed("$1", true);
        assert_eq!(text(), None);

        finish("$1", "two");
        events.record("$1", Kind::NeedsInput, "May I?".into(), Turn::GoesOn);
        assert_eq!(text().as_deref(), Some("two"));
        let two = events.answer("$1").unwrap().at;
        events.new_turn("$1", two - 1);
        assert_eq!(text().as_deref(), Some("two"), "given since");
        events.new_turn("$1", two);
        assert_eq!(text(), None);
        finish("$1", "three");
        events.record("$1", Kind::Finished, TOO_LONG.into(), Turn::Ended(None));
        assert_eq!(text(), None, "not the answer before it");
        finish("$1", "asked before");
        events.record("$1", Kind::NeedsInput, "Which?".into(), Turn::Ended(None));
        assert_eq!(text(), None, "it ended with a question, not that answer");
        finish("$1", "four");
        events.of(&[]);
        assert_eq!(text(), None, "gone with its session");
    }

    #[test]
    fn an_answer_keeps_its_lines_and_no_other_control_characters() {
        let body =
            br#"{"last-assistant-message":"one\r\n\ttwo\u001b]0;x\u0007 \u009b31mthree\u0000"}"#;
        assert_eq!(answer(body).as_deref(), Some("one\n\ttwo]0;x 31mthree"));
        assert_eq!(answer(br#"{"last-assistant-message":" \u0007\n"}"#), None);
    }

    #[test]
    fn all_answers_together_are_bounded_and_the_oldest_goes() {
        let events = Events::default();
        let long = "x".repeat(MAX_ANSWERS / 2);
        for session in ["$1", "$2", "$3"] {
            events.record(
                session,
                Kind::Finished,
                String::new(),
                Turn::Ended(Some(long.clone())),
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(events.answer("$1").is_none());
        assert!(events.answer("$2").is_some() && events.answer("$3").is_some());
    }
}
