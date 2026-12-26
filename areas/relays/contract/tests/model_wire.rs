//! Each type reads back what it writes, so the node and its clients can
//! share one declaration. Responses omit empty fields when written; requests
//! are written whole.

use ahjo_relays_contract::{
    Code, Escalation, RelayListing, Report, ResumeMode, ResumeRequest, RunAttempts, RunProjection,
    RunStart, RunSummary,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

fn reads_back<T: Serialize + DeserializeOwned>(written: Value) -> T {
    let read: T = serde_json::from_value(written.clone()).unwrap();
    assert_eq!(serde_json::to_value(&read).unwrap(), written);
    read
}

#[test]
fn responses_read_back_with_their_empty_fields_left_out() {
    let run = reads_back::<RunProjection>(json!({
        "run_id": "run_a", "status": "waiting_user", "final": false,
        "resume_allowed": false, "epoch": 1, "relay_slug": "hello",
        "relay_id": "msn_a", "relay_rev": 2, "input_card_id": "inp_a",
        "issue": "", "cwd": "/work", "repository": "", "base": "",
        "context_paths": [], "inputs": [{"name": "brief", "kind": "text", "value": "hi"}],
        "outputs": [{"name": "plan", "kind": "text", "value": "done", "card_id": "fmn_a",
                     "port_id": "out", "attempt": 1}],
        "event_count": 2, "started_by": "user",
        "started_at": "2026-11-11T00:00:00Z", "updated_at": "2026-11-11T00:00:01Z",
        "waiting_gates": [{"gate_id": "gte_a", "requested_seq": 2,
                          "requested_at": "2026-11-11T00:00:01Z"}],
        "events": [
            {"seq": 1, "type": "run_started"},
            {"seq": 2, "type": "user_input_requested", "gate_id": "gte_a", "attempt": 1,
             "input_refs": [{"wire_id": "edg_a", "from_card_id": "fmn_a", "from_port_id": "out",
                            "to_port_id": "in", "origin": null}]}
        ]
    }));
    assert_eq!(run.events[1].gate_id, "gte_a");

    reads_back::<Vec<RunSummary>>(json!([{
        "run_id": "run_a", "number": 1, "status": "blocked", "final": false,
        "relay_slug": "hello", "relay_id": "msn_a", "relay_rev": 2,
        "input_card_id": "inp_a", "issue": "", "event_count": 3, "resume_allowed": true,
        "block_code": "limit_spent", "started_by": "user",
        "started_at": "2026-11-11T00:00:00Z", "updated_at": "2026-11-11T00:00:01Z",
        "input_excerpt": "hi", "outputs": [],
        "sessions": [{"session_name": "ahjo-a", "step_id": "fmn_a", "seat_id": "w1"}]
    }]));
    reads_back::<RunAttempts>(json!({"run_id": "run_a", "steps": [{
        "step_id": "fmn_a", "title": "Plan",
        "outputs": [{"id": "out", "label": "Plan", "kind": "text"}],
        "attempts": [{
            "attempt": 1, "status": "done", "started_seq": 3,
            "started_at": "2026-11-11T00:00:00Z", "output_seq": 5,
            "outputs": [{"port_id": "out", "kind": "text", "text": {"text": "plan", "bytes": 4}}],
            "verdicts": [{"gate_id": "gte_a", "evaluation_seq": 6, "pending": true,
                          "reason": {"text": "", "bytes": 0}, "evidence": []}]
        }]
    }]}));
    reads_back::<Vec<Escalation>>(json!([{
        "run_id": "run_a", "seq": 4, "severity": "high", "reason": "stuck",
        "source": "agent", "trigger": "sentinel", "blocks": true
    }]));
    reads_back::<Vec<RelayListing>>(json!([{"slug": "broken", "broken": "dangling link"}]));
}

#[test]
fn findings_read_back_by_their_codes() {
    let report = reads_back::<Report>(json!({
        "errors": [
            {"code": "missing_input", "card_id": "inp_a", "message": "brief is required"},
            {"code": "missing_file", "card_id": "fmn_a", "message": "no such file",
             "path": "/work/brief.md"}
        ],
        "warnings": []
    }));
    assert_eq!(report.errors[1].code, Code::MissingFile);
}

#[test]
fn requests_read_back_whole() {
    let start = reads_back::<RunStart>(json!({
        "relay": "hello", "input_card_id": "inp_a", "step_id": "",
        "expected_rev": 2, "expected_etag": "abc", "cwd": "/work", "repository": "",
        "base": "", "context_paths": [], "issue": "", "actor": "user",
        "inputs": {"brief": "hi"}, "request_id": "req_1"
    }));
    assert_eq!(start.known_machines, None);
    let resume = reads_back::<ResumeRequest>(json!({
        "mode": "redispatch", "take_fail": false, "grant": true, "pick_best": false,
        "reason": "one more attempt", "actor": "user"
    }));
    assert_eq!(resume.mode, ResumeMode::Redispatch);
}
