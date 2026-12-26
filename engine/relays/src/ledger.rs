//! Durable, validated run event ledgers.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::fault::{Fault, Kind};

const RUN_EVENT_MAX_BYTES: usize = 1 << 20;

/// The run ledger's format, written on its first event; a ledger without a
/// number is 1. The node upgrades an older ledger when it opens its runs and
/// refuses a newer one, which a later build wrote.
/// 2: a routed input's gate reason is `reason`, was `response` (ahjo-biq.38.10).
/// 3: a folder conflict's reason names `run show --changed`, was
/// `--changed-paths` (ahjo-0je).
/// 4: a wire is a wire, was an edge (`wire_id`, `routed_wires`), and the seat
/// that typed a user's decision is `seat`, was `relayed_by` (ahjo-b5j.5).
pub const LEDGER_SCHEMA: u64 = 4;

/// One durable event. Event data is private until explicitly projected.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RunEvent {
    #[serde(rename = "ts")]
    pub timestamp: String,
    pub run_id: String,
    pub seq: u64,
    /// The ledger's format (`LEDGER_SCHEMA`), on its first event only.
    #[serde(default, skip_serializing_if = "is_unset")]
    pub schema: u64,
    #[serde(rename = "type")]
    pub kind: String,
    pub actor: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub relay_id: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub relay_rev: i64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub input_card_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub issue: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub card_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub seat_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub gate_id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub wire_id: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub epoch: i64,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub attempt: i64,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub data: Map<String, Value>,
}
impl RunEvent {
    /// Reads what the event recorded under `key`. The refusal names the
    /// event's line and never the value: a chat may read it.
    pub(crate) fn recorded<T: serde::de::DeserializeOwned>(&self, key: &str) -> io::Result<T> {
        self.typed(self.data.get(key).cloned().unwrap_or_default())
    }
    /// [`Self::recorded`] for a value taken from the event's data.
    pub(crate) fn typed<T: serde::de::DeserializeOwned>(&self, value: Value) -> io::Result<T> {
        serde_json::from_value(value).map_err(|_| {
            let fault = Fault {
                // A ledger's events are numbered by their lines.
                place: (self.seq as usize, 0),
                kind: Kind::Field,
            };
            io::Error::other(fault.said(&self.run_id, "ndjson", false))
        })
    }
}
fn is_zero(n: &i64) -> bool {
    *n == 0
}
fn is_unset(n: &u64) -> bool {
    *n == 0
}

/// A ledger's path and identity. All operations lock the file itself, so
/// independent handles cannot interleave reads and appends.
#[derive(Clone, Debug)]
pub struct Ledger {
    path: PathBuf,
    run_id: String,
}

impl Ledger {
    pub fn new(path: impl Into<PathBuf>, run_id: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            run_id: run_id.into(),
        }
    }
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Atomically create the ledger and sync its first event before returning.
    pub fn create(&self, mut event: RunEvent) -> Result<(), crate::Error> {
        (|| -> io::Result<()> {
            if self.run_id.is_empty() || event.kind != "run_started" {
                return Err(invalid("first event must be run_started"));
            }
            event.run_id.clone_from(&self.run_id);
            event.seq = 1;
            event.schema = LEDGER_SCHEMA;
            validate(std::slice::from_ref(&event), &self.run_id).map_err(crate::error::to_io)?;
            let mut options = OpenOptions::new();
            options.read(true).write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options.open(&self.path)?;
            let result = write_event(&mut file, &event).and_then(|()| sync_parent(&self.path));
            if result.is_err() {
                drop(file);
                let _ = std::fs::remove_file(&self.path);
            }
            result
        })()
        .map_err(crate::error::io)
    }

    pub fn read(&self) -> Result<Vec<RunEvent>, crate::Error> {
        (|| -> io::Result<Vec<RunEvent>> {
            let mut file = crate::fault::is_file(&self.path)
                .and_then(|()| File::open(&self.path))
                .map_err(|error| unopened(&self.path, &self.run_id, &error))?;
            file.lock_shared()?;
            read_file(&mut file, &self.run_id)
        })()
        .map_err(crate::error::io)
    }

    /// Assign the next sequence while holding the lock, and sync before return.
    pub fn append(&self, event: RunEvent) -> Result<RunEvent, crate::Error> {
        self.append_checked(event, |_| Ok(()))
            .map_err(crate::error::io)
    }

    /// Validate against the locked ledger before assigning the next sequence.
    pub(crate) fn append_checked(
        &self,
        mut event: RunEvent,
        check: impl FnOnce(&[RunEvent]) -> io::Result<()>,
    ) -> io::Result<RunEvent> {
        let mut file = OpenOptions::new()
            .read(true)
            .append(true)
            .open(&self.path)?;
        file.lock()?;
        let events = read_file(&mut file, &self.run_id)?;
        check(&events)?;
        let first = &events[0];
        let last = events.last().expect("validated ledger is nonempty");
        if matches!(
            last.kind.as_str(),
            "run_succeeded" | "run_failed" | "run_canceled" | "run_picked"
        ) {
            return Err(invalid("run is final"));
        }
        let lifecycle = events.iter().rev().find(|entry| {
            matches!(
                entry.kind.as_str(),
                "run_started"
                    | "run_resumed"
                    | "run_blocked"
                    | "run_succeeded"
                    | "run_failed"
                    | "run_canceled"
                    | "run_picked"
            )
        });
        if let Some(last_lifecycle) = lifecycle {
            if last_lifecycle.kind == "run_blocked" {
                if !matches!(
                    event.kind.as_str(),
                    "run_resumed"
                        | "run_canceled"
                        | "run_failed"
                        | "seat_cleanup"
                        | "user_verdict_recorded"
                ) {
                    return Err(invalid("run epoch is blocked"));
                }
                if event.kind == "run_resumed" {
                    if !last_lifecycle
                        .data
                        .get("resume_allowed")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false)
                    {
                        return Err(invalid("run resume is not allowed"));
                    }
                    if event.epoch == 0 {
                        event.epoch = last_lifecycle.epoch + 1;
                    }
                }
            } else if event.kind == "run_resumed" {
                return Err(invalid("run resume is not allowed"));
            }
        }
        event.run_id.clone_from(&self.run_id);
        event.seq = last.seq + 1;
        if event.actor.is_empty() {
            event.actor.clone_from(&first.actor);
        }
        if event.relay_id.is_empty() {
            event.relay_id.clone_from(&first.relay_id);
        }
        if event.relay_rev == 0 {
            event.relay_rev = first.relay_rev;
        }
        if event.input_card_id.is_empty() {
            event.input_card_id.clone_from(&first.input_card_id);
        }
        if event.issue.is_empty() {
            event.issue.clone_from(&first.issue);
        }
        if event.epoch == 0 {
            event.epoch = last.epoch;
        }
        validate_event(&event, &self.run_id, event.seq)?;
        write_event(&mut file, &event)?;
        Ok(event)
    }
}

/// Whether this build reads a ledger of `schema`: not one a later build wrote.
pub(crate) fn readable(schema: u64) -> Result<(), crate::Error> {
    if schema > LEDGER_SCHEMA {
        return Err(crate::Error::new(
            "unsupported_schema",
            format!("run ledger schema {schema} is newer than this build reads ({LEDGER_SCHEMA})"),
        ));
    }
    Ok(())
}

pub fn validate(events: &[RunEvent], run_id: &str) -> Result<(), crate::Error> {
    readable(events.first().map_or(0, |first| first.schema))?;
    in_order(events, run_id).map_err(|(_, error)| crate::error::io(error))
}
/// The line of the first event that does not belong there, with why.
fn in_order(events: &[RunEvent], run_id: &str) -> Result<(), (usize, io::Error)> {
    if events
        .first()
        .is_none_or(|event| event.kind != "run_started")
    {
        return Err((1, invalid("first event must be run_started")));
    }
    for (i, event) in events.iter().enumerate() {
        validate_event(event, run_id, i as u64 + 1).map_err(|error| (i + 1, error))?;
    }
    Ok(())
}
fn validate_event(event: &RunEvent, run_id: &str, seq: u64) -> io::Result<()> {
    if event.run_id != run_id
        || run_id.is_empty()
        || event.seq != seq
        || event.kind.is_empty()
        || event.actor.is_empty()
        || event.timestamp.is_empty()
    {
        return Err(invalid(
            "event identity, sequence, timestamp, type and actor are required",
        ));
    }
    // An appended event cannot say the ledger is another schema.
    if seq > 1 && event.schema != 0 {
        return Err(invalid("only a ledger's first event carries its schema"));
    }
    Ok(())
}
fn read_file(file: &mut File, run_id: &str) -> io::Result<Vec<RunEvent>> {
    file.seek(SeekFrom::Start(0))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    parse(&bytes, run_id).map_err(|fault| invalid(&fault.said(run_id, "ndjson", false)))
}
/// The events of a run's ledger, or what is wrong with it first.
pub(crate) fn parse(bytes: &[u8], run_id: &str) -> Result<Vec<RunEvent>, Fault> {
    let at = |line, kind| Fault {
        place: (line, 0),
        kind,
    };
    if let Some(fault) = Fault::cut(bytes) {
        return Err(fault);
    }
    let mut events: Vec<RunEvent> = Vec::new();
    for (i, line) in bytes[..bytes.len() - 1]
        .split(|byte| *byte == b'\n')
        .enumerate()
    {
        if line.len() > RUN_EVENT_MAX_BYTES {
            return Err(at(i + 1, Kind::TooLong));
        }
        events.push(serde_json::from_slice(line).map_err(|error| Fault::json(i + 1, &error))?);
    }
    if readable(events[0].schema).is_err() {
        return Err(at(1, Kind::Newer));
    }
    in_order(&events, run_id).map_err(|(line, _)| at(line, Kind::Event))?;
    Ok(events)
}
/// The error of a ledger that could not be opened; it keeps its kind, by
/// which a run that is gone is told from one that is there.
pub(crate) fn unopened(path: &Path, run_id: &str, error: &io::Error) -> io::Error {
    let said = Fault::unreadable(path, error).said(run_id, "ndjson", false);
    io::Error::new(error.kind(), said)
}
/// Whose start made a run, by its first event alone, whatever became of the
/// others.
pub(crate) enum MadeWith {
    /// The client key of that start; empty for one without.
    Key(String),
    /// The first event was never whole. A start writes and syncs it before
    /// it sends out any work, so the run did nothing.
    Nothing,
    /// The first event is there and cannot be understood.
    Unknown(Fault),
}
pub(crate) fn made_with(path: &Path) -> MadeWith {
    let mut first = Vec::new();
    let read = crate::fault::is_file(path)
        .and_then(|()| File::open(path))
        .and_then(|file| {
            BufReader::new(file.take(RUN_EVENT_MAX_BYTES as u64 + 1)).read_until(b'\n', &mut first)
        });
    if let Err(error) = read {
        return MadeWith::Unknown(Fault::unreadable(path, &error));
    }
    let at = |kind| {
        MadeWith::Unknown(Fault {
            place: (1, 0),
            kind,
        })
    };
    if first.len() > RUN_EVENT_MAX_BYTES {
        return at(Kind::TooLong);
    }
    if !first.ends_with(b"\n") {
        return MadeWith::Nothing;
    }
    let first: Value = match serde_json::from_slice(&first) {
        Ok(first) => first,
        Err(error) => return MadeWith::Unknown(Fault::json(1, &error)),
    };
    let Some(data) = first.get("data").and_then(Value::as_object) else {
        return at(Kind::Event);
    };
    // A ledger its node could not upgrade may still have the old name.
    match data.get("request_id").or_else(|| data.get("requestId")) {
        None => MadeWith::Key(String::new()),
        Some(Value::String(key)) => MadeWith::Key(key.clone()),
        Some(_) => at(Kind::Field),
    }
}
fn write_event(file: &mut File, event: &RunEvent) -> io::Result<()> {
    let mut line = serde_json::to_vec(event)?;
    if line.len() > RUN_EVENT_MAX_BYTES {
        return Err(invalid("run event exceeds byte limit"));
    }
    line.push(b'\n');
    file.write_all(&line)?;
    file.sync_all()
}
fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_owned())
}

#[cfg(unix)]
fn sync_parent(path: &Path) -> io::Result<()> {
    File::open(path.parent().unwrap_or_else(|| Path::new(".")))?.sync_all()
}
#[cfg(not(unix))]
fn sync_parent(_: &Path) -> io::Result<()> {
    Ok(())
}
