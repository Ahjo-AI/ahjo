//! Validate the user requests of an older run, their recorded decisions and
//! the routes those took. Nobody asks the user at a gate any more.
use crate::RunEvent;
use std::{
    collections::{BTreeMap, HashSet},
    io,
};

pub(crate) fn validate(events: &[RunEvent]) -> io::Result<()> {
    let mut pending = BTreeMap::<&str, u64>::new();
    let mut routed = HashSet::new();
    for event in events {
        match event.kind.as_str() {
            "gate_evaluating" => {
                pending.remove(event.gate_id.as_str());
            }
            "user_input_requested" => {
                pending.insert(&event.gate_id, event.seq);
            }
            "user_verdict_recorded" => {
                let seq = event
                    .data
                    .get("requested_seq")
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0);
                let verdict = event
                    .data
                    .get("verdict")
                    .and_then(|value| value.as_str())
                    .unwrap_or("");
                if pending.remove(event.gate_id.as_str()) != Some(seq)
                    || !["pass", "fail"].contains(&verdict)
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "user verdict does not answer the pending request",
                    ));
                }
            }
            "gate_verdict" => {
                let Some(seq) = event
                    .data
                    .get("requested_seq")
                    .and_then(|value| value.as_u64())
                    .filter(|seq| *seq > 0)
                else {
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
                        entry.seq == seq
                            && entry.kind == "user_input_requested"
                            && entry.gate_id == event.gate_id
                    })
                    .ok_or_else(|| {
                        io::Error::new(
                            io::ErrorKind::InvalidData,
                            "user verdict names an invalid request",
                        )
                    })?;
                let answer = events
                    .iter()
                    .find(|entry| {
                        entry.seq > seq
                            && entry.seq < event.seq
                            && entry.kind == "user_verdict_recorded"
                            && entry.gate_id == event.gate_id
                            && entry
                                .data
                                .get("requested_seq")
                                .and_then(|value| value.as_u64())
                                == Some(seq)
                    })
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
}
