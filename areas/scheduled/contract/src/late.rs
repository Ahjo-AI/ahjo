//! Sends that went late or not at all, as a prompt's audit says them. The
//! audit's words are the record, so a file needs no field of its own for
//! them and reads on any older node; they are written and read here only.
//! An entry an older node wrote names no send or no times, and is read for
//! what it says.

use jiff::{SignedDuration, Timestamp};

use crate::schedule::ScheduledSend;
use crate::{AuditEntry, ScheduledPrompt};

/// The audit's action for sends that came due and did not go.
pub const MISSED: &str = "missed";
/// The audit's action for a send its schedule made.
pub const SCHEDULED_SEND: &str = "scheduled-send";
/// A send is late once it starts this long after its time.
const LATE: SignedDuration = SignedDuration::from_secs(60);
/// The most times one entry names: the first and the newest.
const NAMED: usize = 20;

/// Sends that came due and did not go, as one entry says them.
#[derive(Clone, Debug, PartialEq)]
pub struct Unsent {
    pub count: usize,
    /// When they were due, oldest first: all of them, or the first and the
    /// newest where they were many. Empty from an older node.
    pub due: Vec<Timestamp>,
}

impl Unsent {
    /// Between which two times more were due than it names.
    pub fn gap(&self) -> Option<(Timestamp, Timestamp)> {
        match self.due[..] {
            [first, next, ..] if self.count > self.due.len() => Some((first, next)),
            _ => None,
        }
    }
}

/// A scheduled send's audit words: how it went, and which send of the
/// schedule it was where it was moved or went late.
pub fn sent_words(status: &str, id: &str, due: ScheduledSend, started: Timestamp) -> String {
    let late = started.duration_since(due.effective) > LATE;
    let moved = match due.moved() {
        true => format!(", moved to {}", due.effective),
        false => String::new(),
    };
    match (due.moved(), late) {
        (false, false) => status.to_string(),
        (true, false) => format!("{status}; its {} send{moved}", due.nominal),
        (_, true) => format!(
            "{status}; its {} send{moved}, late: {id} was due {}",
            due.nominal, due.effective
        ),
    }
}

/// The audit words for the sends due at `due` (oldest first) that did not
/// go, `how` saying why of several; none for none.
pub fn missed_words(due: &[Timestamp], how: &str) -> Option<String> {
    let (first, rest) = due.split_first()?;
    let count = due.len();
    let (sends, how) = match count {
        1 => ("send", how.replace("were", "was")),
        _ => ("sends", how.to_string()),
    };
    let newest = &rest[rest.len().saturating_sub(NAMED - 1)..];
    let times: Vec<String> = std::iter::once(first)
        .chain(newest)
        .map(Timestamp::to_string)
        .collect();
    Some(format!("{count} {sends} {how}: {}", times.join(", ")))
}

impl ScheduledPrompt {
    /// When a kept send was due, where it went late.
    pub fn late(&self, send: &str) -> Option<Timestamp> {
        let entries = self.audit.iter().filter(|a| a.action == SCHEDULED_SEND);
        entries.rev().find_map(|a| {
            let (_, said) = a.message.rsplit_once(", late: ")?;
            let (id, due) = said.split_once(" was due ")?;
            (id == send).then(|| due.parse().ok())?
        })
    }

    /// The sends that came due and did not go, oldest entry first.
    pub fn unsent(&self) -> Vec<Unsent> {
        self.audit.iter().filter_map(unsent).collect()
    }
}

fn unsent(entry: &AuditEntry) -> Option<Unsent> {
    if entry.action != MISSED {
        return None;
    }
    let count = entry.message.split_once(' ')?.0.parse().ok()?;
    let due = (entry.message.split_once(": "))
        .and_then(|(_, times)| times.split(", ").map(|t| t.parse().ok()).collect())
        .unwrap_or_default();
    Some(Unsent { count, due })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    fn prompt(audit: &[(&str, String)]) -> ScheduledPrompt {
        let audit: Vec<_> = audit
            .iter()
            .map(|(action, message)| {
                serde_json::json!({"at": "2026-12-18T07:12:00Z", "action": action, "message": message})
            })
            .collect();
        serde_json::from_value(serde_json::json!({
            "id": "tsk_x", "name": "x", "prompt": "x", "targets": [],
            "schedule": {"type": "cron", "expression": "0 14 * * *", "timezone": "UTC"},
            "enabled": true, "paused": false,
            "created_at": "2026-12-01T08:00:00Z", "updated_at": "2026-12-01T08:00:00Z",
            "audit": audit,
        }))
        .unwrap()
    }

    #[test]
    fn a_late_send_is_read_back_with_when_it_was_due() {
        let due = ScheduledSend::unchanged(at("2026-12-15T14:00:00Z"));
        let moved = ScheduledSend {
            nominal: due.nominal,
            effective: at("2026-12-15T16:00:00Z"),
        };
        let back = at("2026-12-18T07:12:00Z");
        let p = prompt(&[
            (SCHEDULED_SEND, sent_words("success", "a", due, back)),
            (SCHEDULED_SEND, sent_words("success", "b", moved, back)),
            (
                SCHEDULED_SEND,
                sent_words("success", "c", due, due.effective),
            ),
            // An older node's words name no send.
            (
                SCHEDULED_SEND,
                "success; its 2026-12-15T14:00:00Z send, late".into(),
            ),
        ]);
        // As files hold it: words changed here would leave those unread.
        assert_eq!(
            p.audit[0].message,
            "success; its 2026-12-15T14:00:00Z send, late: a was due 2026-12-15T14:00:00Z"
        );
        assert_eq!(p.late("a"), Some(due.effective));
        assert_eq!(p.late("b"), Some(moved.effective), "as it was moved to");
        assert_eq!(p.late("c"), None, "on time");
        assert_eq!(p.late("d"), None);
    }

    #[test]
    fn sends_that_did_not_go_are_read_back_with_when_they_were_due() {
        let hour = |n: i64| at("2026-12-01T00:00:00Z") + SignedDuration::from_hours(n);
        let many: Vec<_> = (0..100).map(hour).collect();
        assert_eq!(missed_words(&[], "were not sent"), None);
        let p = prompt(&[
            (
                MISSED,
                missed_words(&many[..1], "came due and were not sent").unwrap(),
            ),
            (
                MISSED,
                missed_words(&many, "came due and were not sent").unwrap(),
            ),
            (MISSED, "2 sends came due and were not sent".into()),
        ]);
        let read = p.unsent();
        assert_eq!(
            read[0],
            Unsent {
                count: 1,
                due: vec![hour(0)]
            }
        );
        assert_eq!((read[1].count, read[1].due.len()), (100, NAMED));
        assert_eq!(read[1].gap(), Some((hour(0), hour(81))));
        assert_eq!(read[0].gap(), None);
        assert_eq!(
            (read[1].due[0], read[1].due[NAMED - 1]),
            (hour(0), hour(99))
        );
        assert_eq!(
            read[2],
            Unsent {
                count: 2,
                due: vec![]
            },
            "an older node's"
        );
    }
}
