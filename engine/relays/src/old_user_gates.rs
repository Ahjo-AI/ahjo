//! OLD USER GATES: all the engine still does about a gate the user decided.
//! It refuses one in a new relay or a new run, and reads those of older
//! relays and runs. Kept until ahjo-88tt.20 converts them, then removed with
//! `ahjo_relay_model::old_user_gates`, whose words every reader uses.
use crate::{Error, RunEvent};
use ahjo_relay_model::old_user_gates::{ANSWERED, ASKED, asked_seq};
use ahjo_relay_model::{GateKind, Relay};
use std::{
    collections::{BTreeMap, HashSet},
    io,
};

/// Checks the asks of an older run, their recorded answers and the routes
/// those took.
pub(crate) fn validate(events: &[RunEvent]) -> io::Result<()> {
    let mut pending = BTreeMap::<&str, u64>::new();
    let mut routed = HashSet::new();
    for event in events {
        match event.kind.as_str() {
            "gate_evaluating" => {
                pending.remove(event.gate_id.as_str());
            }
            ASKED => {
                pending.insert(&event.gate_id, event.seq);
            }
            ANSWERED => {
                let verdict = event
                    .data
                    .get("verdict")
                    .and_then(|value| value.as_str())
                    .unwrap_or("");
                let asked = pending.remove(event.gate_id.as_str());
                if asked.is_none()
                    || asked != asked_seq(&event.data)
                    || !["pass", "fail"].contains(&verdict)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "user verdict does not answer the pending request",
                    ));
                }
            }
            "gate_verdict" => {
                let Some(seq) = asked_seq(&event.data) else {
                    continue;
                };
                if !routed.insert(seq) || seq >= event.seq {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "user request was routed more than once or out of order",
                    ));
                }
                let request = events
                    .iter()
                    .find(|entry| {
                        entry.seq == seq && entry.kind == ASKED && entry.gate_id == event.gate_id
                    })
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "user verdict names an invalid request",
                        )
                    })?;
                let answer = answer_to(events, event)
                    .filter(|answer| answer.seq > seq && answer.seq < event.seq)
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "user gate route has no recorded decision",
                        )
                    })?;
                // A pick carries the picked attempt's input, not the request's.
                if (!crate::run_pick::is_pick(event)
                    && event.data.get("input_ref") != request.data.get("input_ref"))
                    || event.data.get("verdict") != answer.data.get("verdict")
                    || event.data.get("reason") != answer.data.get("reason")
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "user gate route contradicts its recorded request or decision",
                    ));
                }
            }
            _ => {}
        }
    }
    Ok(())
}

/// The user's answer that led to `verdict`, a `gate_verdict` of an older run.
pub(crate) fn answer_to<'a>(events: &'a [RunEvent], verdict: &RunEvent) -> Option<&'a RunEvent> {
    let seq = asked_seq(&verdict.data)?;
    events.iter().find(|event| {
        event.kind == ANSWERED
            && event.gate_id == verdict.gate_id
            && asked_seq(&event.data) == Some(seq)
    })
}

/// Nobody can put the user on a gate. An old document may keep the user
/// gates it has, so its other edits still save, but no edit adds one.
pub(crate) fn refuse_new(before: Option<&Relay>, after: &Relay) -> Result<(), Error> {
    let had = |id: &str| {
        before.is_some_and(|relay| {
            relay
                .gates
                .iter()
                .any(|gate| gate.id == id && gate.kinds.contains(&GateKind::User))
        })
    };
    let added: Vec<_> = user_gates(after).filter(|id| !had(id)).collect();
    if added.is_empty() {
        return Ok(());
    }
    Err(user_gate_error(&after.slug, &added))
}

/// Starting a run refuses any user gate, old or new.
pub(crate) fn refuse_starting(relay: &Relay) -> Result<(), Error> {
    let gates: Vec<_> = user_gates(relay).collect();
    if gates.is_empty() {
        return Ok(());
    }
    Err(user_gate_error(&relay.slug, &gates))
}

/// A run carries the relay as it stood when it started, so editing the
/// relay cannot let it go on: it says to abort the run and start again.
pub(crate) fn refuse_resuming(id: &str, relay: &Relay) -> Result<(), Error> {
    let gates: Vec<_> = user_gates(relay).collect();
    if gates.is_empty() {
        return Ok(());
    }
    Err(Error::new(
        "invalid_gate_kind",
        format!(
            "run {id} goes on with relay {:?} as it started, which puts the user on gate {}: nobody can put the user on a gate. Abort the run with ahjo run abort, make the gate a code check or a judge, and start a new run; if the user must decide, end the run with a Desk ask",
            relay.slug,
            gates.join(", ")
        ),
    ))
}

fn user_gates(relay: &Relay) -> impl Iterator<Item = &str> {
    relay
        .gates
        .iter()
        .filter(|gate| gate.kinds.contains(&GateKind::User))
        .map(|gate| gate.id.as_str())
}

fn user_gate_error(slug: &str, gates: &[&str]) -> Error {
    Error::new(
        "invalid_gate_kind",
        format!(
            "relay {slug:?} puts the user on gate {}: nobody can put the user on a gate. Make it a code check or a judge; if the user must decide, end the run with a Desk ask",
            gates.join(", ")
        ),
    )
}

/// The gate an older node asked the user at and got no answer, the one asked
/// first when there are several. An answer to an earlier request is none.
pub(crate) fn asked_gate(events: &[RunEvent]) -> Option<String> {
    let mut open: Vec<(&str, u64)> = Vec::new();
    for event in events {
        let gate = event.gate_id.as_str();
        match event.kind.as_str() {
            "gate_evaluating" => open.retain(|(asked, _)| *asked != gate),
            ASKED => {
                open.retain(|(asked, _)| *asked != gate);
                open.push((gate, event.seq));
            }
            ANSWERED => {
                let of = asked_seq(&event.data);
                open.retain(|(asked, seq)| *asked != gate || of.is_some_and(|of| of != *seq));
            }
            _ => {}
        }
    }
    open.first().map(|(gate, _)| (*gate).to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn event(seq: u64, kind: &str, data: serde_json::Value) -> RunEvent {
        RunEvent {
            seq,
            kind: kind.into(),
            gate_id: "review".into(),
            data: data.as_object().unwrap().clone(),
            ..Default::default()
        }
    }
    #[test]
    fn a_route_must_match_the_exact_request_and_recorded_reason() {
        let request = event(
            1,
            "user_input_requested",
            json!({"input_ref":{"text":"approved"}}),
        );
        let answer = event(
            2,
            "user_verdict_recorded",
            json!({"requested_seq":1,"verdict":"pass","reason":"  yes\n"}),
        );
        let route = event(
            3,
            "gate_verdict",
            json!({"requested_seq":1,"verdict":"pass","reason":"  yes\n","input_ref":{"text":"approved"}}),
        );
        assert!(validate(&[request.clone(), answer.clone(), route.clone()]).is_ok());
        let mut altered = route;
        altered.data.insert("reason".into(), "yes".into());
        assert!(validate(&[request.clone(), answer, altered]).is_err());
        let newer = event(2, "gate_evaluating", json!({}));
        let stale = event(
            3,
            "user_verdict_recorded",
            json!({"requested_seq":1,"verdict":"pass"}),
        );
        assert!(validate(&[request, newer, stale]).is_err());
    }

    #[test]
    fn a_run_left_at_two_gates_is_at_the_one_asked_first() {
        let at = |seq, kind: &str, gate: &str, of: u64| RunEvent {
            seq,
            kind: kind.into(),
            gate_id: gate.into(),
            data: serde_json::Map::from_iter([("requested_seq".to_owned(), of.into())]),
            ..Default::default()
        };
        let mut events = vec![
            at(1, "user_input_requested", "one", 0),
            at(2, "user_input_requested", "two", 0),
        ];
        assert_eq!(asked_gate(&events).as_deref(), Some("one"));
        // Asked anew, the answer to the first request does not count.
        events.push(at(3, "gate_evaluating", "one", 0));
        assert_eq!(asked_gate(&events).as_deref(), Some("two"));
        events.push(at(4, "user_verdict_recorded", "two", 2));
        events.push(at(5, "user_input_requested", "one", 0));
        events.push(at(6, "user_verdict_recorded", "one", 1));
        assert_eq!(asked_gate(&events).as_deref(), Some("one"));
        events.push(at(7, "user_verdict_recorded", "one", 5));
        assert_eq!(asked_gate(&events), None);
    }
}
