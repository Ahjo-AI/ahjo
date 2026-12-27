//! Recorded Archon outcomes retain their order and payloads, with the seat
//! vocabulary updated to match the current wire and fixture identifiers.
use serde_json::{Map, Value};
use std::path::PathBuf;

pub struct Scratch(pub PathBuf);
impl Scratch {
    pub fn new() -> Self {
        let mut b = [0; 8];
        getrandom::fill(&mut b).unwrap();
        let p = std::env::temp_dir()
            .join(format!("ahjo-99-run-parity-{}", u64::from_ne_bytes(b)))
            .join("relays");
        std::fs::create_dir_all(p.join("relays")).unwrap();
        // The engine runs git itself: it reads the test's home, not the user's.
        ahjo_testkit::home(&p.with_file_name("home"));
        std::fs::create_dir_all(p.join("roles")).unwrap();
        std::fs::write(
            p.join("roles/critic.toml"),
            include_str!("../parity/roles/critic.toml"),
        )
        .unwrap();
        std::fs::write(
            p.join("relays/hello.relay.toml"),
            include_str!("../parity/runs/relays/solo-lab.relay.toml"),
        )
        .unwrap();
        std::fs::write(
            p.join("relays/admission-findings.relay.toml"),
            include_str!("../parity/runs/relays/admission-findings.relay.toml").replace(
                "harness = \"wrong\"\neffort = \"low\"",
                "harness = \"claude-code\"\neffort = \"ultra\"",
            ),
        )
        .unwrap();
        Self(p)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}
pub fn normalized_ledger(root: &Scratch, id: &str) -> Vec<Value> {
    let lines = std::fs::read_to_string(root.0.join("runs").join(format!("{id}.ndjson"))).unwrap();
    lines
        .lines()
        .map(|line| {
            let event: Value = serde_json::from_str(line).unwrap();
            let mut result = Map::new();
            for key in ["type", "card_id", "gate_id", "seat_id", "attempt"] {
                if let Some(value) = event.get(key) {
                    result.insert(key.into(), value.clone());
                }
            }
            for key in ["status", "verdict", "outcome", "code"] {
                if let Some(value) = event["data"].get(key) {
                    result.insert(key.into(), value.clone());
                }
            }
            Value::Object(result)
        })
        .collect()
}

pub fn gated_relay(settings: &str) -> String {
    let solo = include_str!("../parity/runs/relays/solo-lab.relay.toml");
    let relay = solo.replace("to = \"end_done:in\"", "to = \"gate_review:in\"");
    format!(
        "{relay}\n[[gate]]\nid = \"gate_review\"\ntitle = \"Review\"\n{settings}\n\n[[end]]\nid = \"end_rejected\"\ntitle = \"Rejected\"\noutcome = \"rejected\"\n\n[[wire]]\nid = \"edge_pass\"\nfrom = \"gate_review:pass\"\nto = \"end_done:in\"\n\n[[wire]]\nid = \"edge_fail\"\nfrom = \"gate_review:fail\"\nto = \"end_rejected:in\"\n"
    )
}

pub fn assert_payload_parity(root: &Scratch, id: &str, expected: &str) {
    payload_parity(root, id, expected, false);
}

/// Concurrent branches have independent event order; preserve each node's full
/// sequence and verify the recorded verdict references the actual request.
pub fn assert_concurrent_payload_parity(root: &Scratch, id: &str, expected: &str) {
    payload_parity(root, id, expected, true);
}

pub fn assert_concurrent_ledger(actual: &[Value], expected: &[Value]) {
    fn streams(events: &[Value]) -> std::collections::BTreeMap<String, Vec<Value>> {
        let mut result = std::collections::BTreeMap::<String, Vec<Value>>::new();
        for event in events {
            let key = event["card_id"].as_str().unwrap_or("run").to_owned();
            result.entry(key).or_default().push(event.clone());
        }
        result
    }
    assert_eq!(streams(actual), streams(expected));
}

fn payload_parity(root: &Scratch, id: &str, expected: &str, concurrent: bool) {
    fn stable(value: &mut Value, id: &str) {
        match value {
            Value::String(text) => {
                *text = text
                    .replace(&format!("ledger://{id}/"), "ledger://<run>/")
                    .replace("archon-verdict", "ahjo-verdict")
                    .replace("archon-outputs", "ahjo-outputs")
            }
            Value::Array(values) => values.iter_mut().for_each(|v| stable(v, id)),
            Value::Object(values) => {
                for key in ["artifact_ref", "report_ref", "kind"] {
                    if values.get(key).and_then(Value::as_str) == Some("") {
                        values.remove(key);
                    }
                }
                values.values_mut().for_each(|v| stable(v, id));
            }
            _ => {}
        }
    }
    let text = std::fs::read_to_string(root.0.join("runs").join(format!("{id}.ndjson"))).unwrap();
    // Each gate's latest request so far: the one a verdict answers.
    let mut requests = std::collections::BTreeMap::<String, u64>::new();
    let actual: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter_map(|event| {
            let kind = event["type"].as_str().unwrap();
            let gate = event["gate_id"].as_str().unwrap_or_default();
            if kind == "user_input_requested" {
                requests.insert(gate.to_owned(), event["seq"].as_u64().unwrap());
            }
            if ![
                "card_started",
                "gate_evaluating",
                "gate_kind_result",
                "user_verdict_recorded",
                "gate_verdict",
                "run_failed",
            ]
            .contains(&kind)
            {
                return None;
            }
            let mut result = Map::new();
            for key in ["type", "card_id", "gate_id", "attempt"] {
                if let Some(value) = event.get(key) {
                    result.insert(key.into(), value.clone());
                }
            }
            for key in [
                "input_refs",
                "input_ref",
                "reason",
                "requested_seq",
                "routed_wires",
                "verdict",
                "evidence",
            ] {
                if let Some(value) = event["data"].get(key) {
                    let mut value = value.clone();
                    if concurrent && key == "requested_seq" {
                        assert_eq!(
                            value.as_u64(),
                            requests.get(gate).copied(),
                            "verdict must reference its actual request"
                        );
                        value = Value::String("<request>".into());
                    }
                    stable(&mut value, id);
                    result.insert(key.into(), value);
                }
            }
            Some(Value::Object(result))
        })
        .collect();
    let mut expected: Vec<Value> = expected
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    if concurrent {
        for event in &mut expected {
            if let Some(value) = event.get_mut("requested_seq") {
                *value = Value::String("<request>".into());
            }
        }
        assert_concurrent_ledger(&actual, &expected);
    } else {
        assert_eq!(actual, expected);
    }
}

/// Makes a finished run of `gated_relay` with a code gate one that an older
/// node left waiting at the gate for the user, which no node starts now.
/// No coordinator may have the state open.
pub fn left_at_a_user_gate(root: &std::path::Path, id: &str) {
    let runs = root.join("runs");
    let snapshot = runs.join(format!("{id}.snapshot.toml"));
    let frozen = std::fs::read_to_string(&snapshot).unwrap();
    let old = frozen.replace("kinds = [\"code\"]", "kinds = [\"code\", \"user\"]");
    assert_ne!(old, frozen, "{frozen}");
    std::fs::write(&snapshot, old).unwrap();
    let path = runs.join(format!("{id}.ndjson"));
    let mut events: Vec<Value> = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let at = (events.iter())
        .position(|e| e["type"] == "gate_evaluating")
        .unwrap();
    let mut request = events[at].clone();
    // The check had answered: the gate asked the user after it, naming it.
    let checked = (events.iter())
        .position(|e| e["type"] == "gate_kind_result")
        .unwrap();
    let code = events[checked].clone();
    request["data"]["kind_result_seqs"] = serde_json::json!({"code": code["seq"]});
    for (from, to) in [
        ("verdict", "code_verdict"),
        ("reason", "code_reason"),
        ("result_encoding", "result_encoding"),
        ("result_sha256", "result_sha256"),
        ("gate_binding_id", "gate_binding_id"),
        ("evidence", "evidence"),
    ] {
        request["data"][to] = code["data"][from].clone();
    }
    events.truncate(checked + 1);
    request["seq"] = (events.len() + 1).into();
    request["type"] = "user_input_requested".into();
    events.push(request);
    let lines: Vec<_> = events.iter().map(Value::to_string).collect();
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
}

/// Judges whose verdicts a test scripts: a judge step (`judge_…`) answers
/// with the next verdict of its own script.
#[derive(Clone, Default)]
pub struct ScriptedJudges(std::sync::Arc<std::sync::Mutex<Scripts>>);

/// Each judge step's verdicts and reasons, in the order it gives them.
type Scripts = std::collections::BTreeMap<String, Vec<(String, String)>>;

impl ScriptedJudges {
    pub fn script(&self, judge: &str, verdicts: &[(&str, &str)]) {
        let verdicts = verdicts.iter().map(|(v, r)| ((*v).into(), (*r).into()));
        (self.0.lock().unwrap()).insert(judge.into(), verdicts.collect());
    }

    /// The text a judge step answers with, or none for a step that is not
    /// a judge.
    pub fn verdict(&self, step: &str) -> Option<String> {
        if !step.starts_with("judge_") {
            return None;
        }
        let (verdict, reason) = (self.0.lock().unwrap())
            .get_mut(step)
            .filter(|script| !script.is_empty())
            .map(|script| script.remove(0))
            .unwrap_or_else(|| panic!("{step} has no verdict left"));
        Some(format!(
            "```ahjo-verdict\n{}\n```",
            serde_json::json!({"verdict": verdict, "reason": reason, "evidence": []})
        ))
    }
}

/// The lab's answer to a step, saying `text` on each output.
pub fn answer_with(
    text: String,
    request: ahjo_relay_engine::StepExecution,
    events: ahjo_relay_engine::ExecutionSink,
) -> Result<ahjo_relay_engine::StepResult, ahjo_relay_engine::Error> {
    use ahjo_relay_engine::Executor;
    let mut result = ahjo_relay_engine::LabExecutor.execute_step(request, events)?;
    result.text.clone_from(&text);
    for value in result.outputs.values_mut() {
        value["text"] = text.clone().into();
    }
    Ok(result)
}
