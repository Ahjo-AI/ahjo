//! The scheduled area's commands and events. The node and the app share the
//! same prompt document and the commands' request types ([`commands`]).

use std::collections::BTreeMap;

pub mod commands;
pub mod late;
pub mod schedule;

/// Who acted on a prompt, in the words the relays use: the user, or an
/// agent as `agent:<name>`.
pub use ahjo_relay_model::{USER, actor_from, valid_actor};

use jiff::Timestamp;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Watch prompt changes while the Scheduled page is shown.
pub const WATCH: u8 = 0xc8;
/// The node's prompts changed; the page should read them again.
pub const CHANGED: u8 = 0xc0;
/// Every frame kind of the scheduled area, both ways.
pub const KINDS: ahjo_core::frame::Kinds = &[CHANGED..=CHANGED, WATCH..=WATCH];

/// `0xc0` alone: the prompts changed.
pub fn changed() -> Vec<u8> {
    vec![CHANGED]
}

/// The prompt does not exist.
pub const NOT_FOUND: &str = "not_found";
/// A request that cannot be kept: a bad prompt, schedule or JSON.
pub const BAD_REQUEST: &str = "bad_request";
/// A target names a session this node does not have.
pub const TARGET_NOT_FOUND: &str = "target_not_found";
/// The prompt is being modified or sent by another call.
pub const CONFLICT: &str = "conflict";
/// The node's own failure: a file that cannot be written.
pub const INTERNAL: &str = "internal";

/// Refused because the caller does not say it reads a prompt's changed
/// sends ([`CHANGED_SENDS`]) and this one has some: [`UPDATE_AHJO`].
pub const UPDATE_REQUIRED: &str = "update_required";
/// Refused because this node does not move single sends now.
pub const MOVES_OFF: &str = "moves_off";
/// What a caller that does not read changed sends is told of a prompt
/// that has them, as its `held` and as an [`UPDATE_REQUIRED`] refusal.
pub const UPDATE_AHJO: &str =
    "its sends were moved on this node; update Ahjo to read or change this schedule";
/// What a caller names in `reads` to be given a prompt's changed sends.
pub const CHANGED_SENDS: &str = "changed_sends";
pub const SUCCESS: &str = "success";
/// How a send refused because its prompt is held begins; why follows the
/// colon, as the prompt's `held` says it.
pub const HELD: &str = "nothing was sent and the prompt is held";
pub const ERROR: &str = "error";
/// Some targets took the prompt and others did not.
pub const PARTIAL: &str = "partial";
/// The receipt a guarded submit stores; it does not claim the program took
/// the prompt.
pub const SUBMIT_KEY_DISPATCHED: &str =
    "pasted; submit key dispatched (application acceptance unconfirmed)";

/// A session by its Unix user and name; sockets are the node's business.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Target {
    pub session_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unix_user: String,
}

impl Target {
    pub fn label(&self) -> String {
        if self.unix_user.is_empty() {
            self.session_name.clone()
        } else {
            format!("{}/{}", self.unix_user, self.session_name)
        }
    }
}

/// An interval, cron or once trigger: CHROTE's schema, and `once`, Ahjo's.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Schedule {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub expression: String,
    #[serde(default)]
    pub timezone: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub every_minutes: i64,
    /// An interval as a Go duration (`24h`, `1h30m`), as CHROTE's files
    /// may have it instead of `every_minutes`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub duration: String,
    /// When a `once` schedule sends, its one time. Not CHROTE's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<Timestamp>,
}

fn is_zero(n: &i64) -> bool {
    *n == 0
}

/// One target's part of a send.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TargetSend {
    pub session_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub unix_user: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pane: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub submit_key_dispatched: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SendEntry {
    pub id: String,
    pub trigger: String,
    pub started_at: Timestamp,
    pub finished_at: Timestamp,
    pub status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<TargetSend>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AuditEntry {
    pub at: Timestamp,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub actor: String,
    pub action: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub message: String,
}

/// The persisted prompt document, also returned by the node.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ScheduledPrompt {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub targets: Vec<Target>,
    /// Which session each target meant, by its label, learned when the
    /// target was chosen: its id and the server it was on,
    /// `<session id> <server pid>:<server start>` (see [`tied_session`]).
    /// On the same server a session that has the name but not the id is
    /// another one, and the prompt is held rather than typed into it. On
    /// another server (tmux restarted, as at a reboot, and ids began
    /// again) the session that has the name is the one meant. Not
    /// CHROTE's; a target without one learns it at its next send.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub session_ids: BTreeMap<String, String>,
    pub schedule: Schedule,
    /// Single sends of the schedule moved to another time or skipped, as
    /// written; [`ScheduledPrompt::send_changes`] reads them against the
    /// schedule. Kept apart from the prompt's text and targets, and left
    /// out of the file while there are none, so a file without them reads
    /// and is written as before. A node older than this field does not read
    /// a file that has them and holds it, leaving the file as it is
    /// (`node/src/store.rs`). Not CHROTE's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_sends: Vec<ChangedSend>,
    pub enabled: bool,
    pub paused: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_send: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_send: Option<Timestamp>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub last_status: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub created_by: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub updated_by: String,
    pub created_at: Timestamp,
    pub updated_at: Timestamp,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent_sends: Vec<SendEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub audit: Vec<AuditEntry>,
    /// Why the node holds the prompt back and will not fire it (its send could
    /// not be written ahead or recorded, it was mid-send when the node
    /// stopped, or its file stopped reading) until it is edited or resumed.
    /// Not CHROTE's; said by the API, never written to the file.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub held: String,
    /// The targets, by label, whose name another session has now on the
    /// server the prompt was tied on, so a send would not reach them until
    /// the prompt is saved again ([`ScheduledPrompt::session_ids`]). Said by the API as
    /// the sessions stand when it is asked, never written to the file. A
    /// session that has the name on a restarted server is the one meant
    /// and is not here. Not CHROTE's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replaced: Vec<String>,
    /// A send begun and not yet recorded, written before anything is sent:
    /// found on a prompt as the node starts, it means the node stopped
    /// mid-send, and the prompt is held rather than sent again. Not CHROTE's;
    /// CHROTE ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sending: Option<Sending>,
}

impl ScheduledPrompt {
    /// Whether the schedule is keeping it.
    pub fn live(&self) -> bool {
        self.enabled && !self.paused
    }

    /// Its changed sends, checked against its schedule
    /// ([`schedule::SendChanges`]): refused, saying why, when they do not
    /// suit it. None at all always read.
    pub fn send_changes(&self) -> Result<schedule::SendChanges, schedule::Invalid> {
        schedule::SendChanges::new(
            &self.schedule,
            self.changed_sends.iter().map(|c| (c.nominal, c.change)),
        )
    }

    /// The next send, as a reader on another computer works it out: with
    /// its changed sends its times are its schedule's, read in the node's
    /// own zone ([`schedule::as_read_on`]). Refused where that is needed
    /// and the node does not say it.
    pub fn next_send_on(
        &self,
        node_zone: Option<&str>,
        now: Timestamp,
    ) -> Result<Option<schedule::ScheduledSend>, schedule::Invalid> {
        if self.changed_sends.is_empty() {
            return self.next_scheduled_send(now);
        }
        let schedule = schedule::as_read_on(&self.schedule, node_zone)
            .ok_or_else(|| schedule::Invalid::new("its node does not say its time zone"))?;
        ScheduledPrompt {
            schedule,
            ..self.clone()
        }
        .next_scheduled_send(now)
    }

    /// Its next send as it goes at `now`, with the time its schedule gives
    /// it: the node's `next_send` where no send is changed; with changes,
    /// the first send that goes after now, or from the node's `next_send` on
    /// where that has come and not gone, a moved send at the time it moved
    /// to and a skipped one passed over ([`schedule::next_effective`]).
    /// None where the node has no next send (paused, off, or a once that
    /// has sent); refused where the changes do not read.
    pub fn next_scheduled_send(
        &self,
        now: Timestamp,
    ) -> Result<Option<schedule::ScheduledSend>, schedule::Invalid> {
        let changes = self.send_changes()?;
        let Some(next) = self.next_send else {
            return Ok(None);
        };
        if changes.is_empty() {
            return Ok(Some(schedule::ScheduledSend::unchanged(next)));
        }
        let after = next
            .checked_sub(jiff::SignedDuration::from_nanos(1))
            .unwrap_or(next)
            .min(now);
        Ok(schedule::next_effective(&self.schedule, &changes, after).ok())
    }
}

/// One send of a prompt's schedule changed: the time the schedule gives it
/// (`nominal`, which with the prompt's id names the send, at full
/// precision) and what happens to it instead. Written in the prompt's file
/// as `{"nominal": "<instant>", "change": {"move_to": "<instant>"}}` or
/// `{"nominal": "<instant>", "change": "skip"}`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangedSend {
    pub nominal: Timestamp,
    pub change: schedule::SendChange,
}

/// A send in progress, as written ahead of its delivery.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Sending {
    pub send_id: String,
    pub trigger: String,
    pub started_at: Timestamp,
}

/// The session id of a [`ScheduledPrompt::session_ids`] entry, without its server.
pub fn tied_session(tie: &str) -> &str {
    tie.split_once(' ').map_or(tie, |(session, _)| session)
}

/// Trimmed, without empties or repeats, in the caller's order.
pub fn normalize_targets(targets: impl IntoIterator<Item = Target>) -> Vec<Target> {
    let mut out: Vec<Target> = vec![];
    for t in targets {
        let t = Target {
            session_name: t.session_name.trim().into(),
            unix_user: t.unix_user.trim().into(),
        };
        if !t.session_name.is_empty() && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the node says of a prompt reaches the app: why it is held, and
    /// which session each target was chosen as.
    #[test]
    fn a_held_prompt_reads_back_as_held_with_its_sessions() {
        let said = r#"{"id":"tsk_1","name":"n","prompt":"p","targets":[{"session_name":"ops"}],
            "session_ids":{"ops":"$3"},"schedule":{"type":"interval","every_minutes":5},
            "enabled":true,"paused":false,"created_at":"2026-06-27T14:00:00Z",
            "updated_at":"2026-06-27T14:00:00Z","held":"session ops is another session now"}"#;
        let prompt: ScheduledPrompt = serde_json::from_str(said).unwrap();
        assert_eq!(prompt.held, "session ops is another session now");
        assert_eq!(prompt.session_ids["ops"], "$3");
    }
}
