//! A run in time, as its ledger tells it: when each step worked, when a
//! gate waited for the user, when the run stood blocked until a resume,
//! and the moments between (a verdict, an agent's answer, a stop).
//!
//! Every time is given twice: as RFC 3339 text and as Unix milliseconds
//! (`*_ms`). A reader places things by the milliseconds, which the node
//! worked out once: a ledger's clock that stepped back across a restart is
//! held at the time before, and the text says the same time.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct RunTimeline {
    pub run_id: String,
    /// RFC 3339, as every time here. Empty when no event's time can be read.
    pub started_at: String,
    pub started_ms: u64,
    /// When the run ended, or empty (and 0) while it goes on.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ended_at: String,
    #[serde(default, skip_serializing_if = "is_zero_ms")]
    pub ended_ms: u64,
    /// The ledger's last event: where what still goes on is drawn up to.
    pub last_ms: u64,
    /// How long some step was working, overlaps counted once.
    pub worked_ms: u64,
    /// How long the run stood blocked, waiting for a resume.
    pub blocked_ms: u64,
    /// How long a gate waited for the user while nothing else went on: no
    /// step worked and the run was not blocked. Each moment counts once, so
    /// the three add up to no more than the run took.
    pub waited_ms: u64,
    /// How many ledger events had a time that could not be read. Each is
    /// placed at the event before it; when no event's time can be read,
    /// nothing is placed and `spans` and `marks` are empty.
    #[serde(default, skip_serializing_if = "is_zero_ms")]
    pub unreadable: u64,
    /// In the order they began.
    pub spans: Vec<TimelineSpan>,
    /// In the order they happened.
    pub marks: Vec<TimelineMark>,
    /// Waits inside a seat's turn that the ledger cannot see, read from
    /// the seat's own conversation: a heavy queue, a CI watch, a sleep or
    /// poll loop. In the order they began; each lies inside its attempt's
    /// work span. Given with `ahjo run show --timeline`, which reads the
    /// conversations on this node.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turn_waits: Vec<TurnWait>,
    /// Why some conversation could not be read for `turn_waits`, or empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub turn_waits_error: String,
}

/// A wait inside a seat's turn, as its conversation tells it.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct TurnWait {
    pub kind: TurnWaitKind,
    /// The step whose attempt waited, and the seat whose agent did.
    pub card_id: String,
    pub attempt: i64,
    pub seat_id: String,
    pub from: String,
    pub from_ms: u64,
    pub until: String,
    pub until_ms: u64,
    /// `until_ms - from_ms`.
    pub ms: u64,
    /// The wait in plain words, such as `Waited for room`.
    pub said: String,
    /// The command that waited, as the conversation names it.
    pub command: String,
}

/// What a seat's agent waited for inside its turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TurnWaitKind {
    /// Its build, test or graphics job waited for room.
    Heavy,
    /// It watched a CI run (`gh run watch`, `gh pr checks --watch`).
    Ci,
    /// It slept or polled in a loop.
    Sleep,
}

/// Something that lasted. A step's attempt is one span from its start to
/// its output, or several when the run blocked in between.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct TimelineSpan {
    pub kind: SpanKind,
    /// The step that worked, the gate that waited, or the step a block
    /// stopped at; empty for a block of the whole run.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub card_id: String,
    /// The step's attempt; 0 for a block.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attempt: i64,
    pub from: String,
    pub from_ms: u64,
    /// Empty while it goes on.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub until: String,
    /// The ledger's last event while it goes on.
    pub until_ms: u64,
    /// `until_ms - from_ms`.
    pub ms: u64,
    pub end: SpanEnd,
    /// A block's code (`coordinator_shutdown`, `seat_stuck`), else empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    /// Why, in plain words: a block's reason, or a failed attempt's.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// Who resumed a block (`user`, `ahjo:restart`, `agent:<name>`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resumed_by: String,
    /// The words they resumed it with.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub resume_reason: String,
    /// The paths `reason` names, when it lists what changed in a folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<NamedPaths>,
    /// The ledger event that started it: a block's `run_blocked`.
    #[serde(default, skip_serializing_if = "is_zero_ms")]
    pub seq: u64,
}

impl TimelineSpan {
    /// A span of `kind` at `card_id`'s `attempt`, `from_ms` to `until_ms`,
    /// with the times as text; everything else empty.
    pub fn new(
        kind: SpanKind,
        card_id: &str,
        attempt: i64,
        (from, from_ms): (&str, u64),
        (until, until_ms): (&str, u64),
        end: SpanEnd,
    ) -> Self {
        Self {
            kind,
            card_id: card_id.to_owned(),
            attempt,
            from: from.to_owned(),
            from_ms,
            until: until.to_owned(),
            until_ms,
            ms: until_ms.saturating_sub(from_ms),
            end,
            code: String::new(),
            reason: String::new(),
            resumed_by: String::new(),
            resume_reason: String::new(),
            paths: None,
            seq: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpanKind {
    /// A step working on an attempt.
    Work,
    /// A gate waiting for the user to decide or pick.
    WaitForUser,
    /// The run blocked until a resume.
    Blocked,
}

/// How a span ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SpanEnd {
    /// It goes on.
    Going,
    /// The attempt gave its output, the gate was answered, the block resumed.
    Done,
    /// The attempt failed.
    Failed,
    /// The run blocked while the attempt worked; it goes on in a later span.
    Blocked,
    /// The step started another attempt before this one gave its output.
    Replaced,
    /// The run ended first: stopped, failed or finished elsewhere.
    RunEnded,
}

/// A moment.
#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct TimelineMark {
    pub kind: MarkKind,
    /// The step or gate it happened at; empty for the run itself.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub card_id: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attempt: i64,
    pub at: String,
    pub at_ms: u64,
    /// A verdict's `pass` or `fail`, an agent's answer status (`ok`,
    /// `abandoned`), or how the run ended (`succeeded`, `failed`,
    /// `canceled`, `picked`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub status: String,
    /// In plain words.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// Who acted, where it matters: who stopped the run.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub actor: String,
    /// The paths `detail` names, when it lists what changed in a folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paths: Option<NamedPaths>,
    /// A verdict's step whose `attempt` it judged.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub judged: String,
    /// The ledger event it was.
    #[serde(default, skip_serializing_if = "is_zero_ms")]
    pub seq: u64,
}

impl TimelineMark {
    /// A moment of `kind` at `card_id`'s `attempt`, event `seq` at `at`;
    /// everything else empty.
    pub fn new(
        kind: MarkKind,
        card_id: &str,
        attempt: i64,
        seq: u64,
        (at, at_ms): (&str, u64),
    ) -> Self {
        Self {
            kind,
            card_id: card_id.to_owned(),
            attempt,
            at: at.to_owned(),
            at_ms,
            status: String::new(),
            detail: String::new(),
            actor: String::new(),
            paths: None,
            judged: String::new(),
            seq,
        }
    }
}

/// The paths a reason lists, as it lists them: a folder's changed files.
/// A reader shows the first few of `paths` in place of `list` and counts
/// the rest, with the whole reason one click away.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub struct NamedPaths {
    /// The words of the reason that list them, exactly as they stand in it.
    pub list: String,
    /// The paths it names, in its order: all of them, or the first few
    /// when the reason itself names only those.
    pub paths: Vec<String>,
    /// How many paths changed in all.
    pub total: u64,
}

/// What an engine reason says before the paths a folder changed at.
const CHANGED_AT: [&str; 2] = [
    "changed since the attempt started: ",
    "changed during publication: ",
];

/// The paths `reason` lists when it says a run folder changed under an
/// attempt, in either form the engine wrote: every path (before
/// 2026-12-02), or `N paths, a, b and M more`.
pub fn named_paths(reason: &str) -> Option<NamedPaths> {
    let start = CHANGED_AT
        .iter()
        .find_map(|lead| reason.find(lead).map(|at| at + lead.len()))?;
    let tail = &reason[start..];
    // The list ends where the reason goes on: `; resumed`, `. Put the run
    // folder back`, ` (`ahjo run show`, a new line.
    let end = ["; ", ". ", " (", "\n"]
        .iter()
        .filter_map(|stop| tail.find(stop))
        .min()
        .unwrap_or(tail.len());
    let list = tail[..end].trim_end_matches('.');
    if list.is_empty() {
        return None;
    }
    let counted = list
        .split_once(" paths, ")
        .and_then(|(count, rest)| Some((count.parse::<u64>().ok()?, rest)));
    let (total, named) = match counted {
        Some((total, rest)) => {
            let named = rest
                .rsplit_once(" and ")
                .filter(|(_, more)| more.ends_with(" more"))
                .map_or(rest, |(named, _)| named);
            (total, named)
        }
        None => (0, list),
    };
    let paths: Vec<String> = named.split(", ").map(str::to_owned).collect();
    Some(NamedPaths {
        list: list.to_owned(),
        total: total.max(paths.len() as u64),
        paths,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum MarkKind {
    /// A seat's agent said it was done.
    Answered,
    /// A seat that had answered was sent its brief again.
    SentAgain,
    /// Something went wrong at a step: the reason a block follows.
    Problem,
    /// A gate's verdict on an attempt.
    Verdict,
    /// The run ended.
    Ended,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

fn is_zero_ms(n: &u64) -> bool {
    *n == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_listing_changed_paths_names_them_in_either_form() {
        let every = named_paths(
            "Publishing attempt 4: run folder changed since the attempt started: a.js, b.js, c.js; resumed: x, y",
        )
        .unwrap();
        assert_eq!(every.list, "a.js, b.js, c.js");
        assert_eq!(every.paths, ["a.js", "b.js", "c.js"]);
        assert_eq!(every.total, 3);
        let counted = named_paths(
            "run folder changed since the attempt started: 1101 paths, a, b and 1099 more (`ahjo run show r --changed` lists all of them). Put the run folder back",
        )
        .unwrap();
        assert_eq!(counted.list, "1101 paths, a, b and 1099 more");
        assert_eq!(counted.paths, ["a", "b"]);
        assert_eq!(counted.total, 1101);
        assert_eq!(named_paths("the seat stopped: a, b, c"), None);
    }
}
