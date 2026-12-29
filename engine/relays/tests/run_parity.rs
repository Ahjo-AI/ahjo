use ahjo_relay_engine::{AdmissionFailure, Coordinator, LabExecutor, RunSettings};
use ahjo_relay_model::RunStart;
use serde_json::{Map, Value};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, Instant},
};
struct Scratch(PathBuf);
impl Scratch {
    fn new() -> Self {
        let mut b = [0; 8];
        getrandom::fill(&mut b).unwrap();
        let p = std::env::temp_dir()
            .join(format!("ahjo-99-run-parity-{}", u64::from_ne_bytes(b)))
            .join("relays");
        std::fs::create_dir_all(p.join("relays")).unwrap();
        std::fs::create_dir_all(p.join("roles")).unwrap();
        std::fs::write(
            p.join("roles/critic.toml"),
            include_str!("parity/roles/critic.toml"),
        )
        .unwrap();
        std::fs::write(
            p.join("relays/hello.relay.toml"),
            include_str!("parity/runs/relays/solo-lab.relay.toml"),
        )
        .unwrap();
        std::fs::write(
            p.join("relays/admission-findings.relay.toml"),
            include_str!("parity/runs/relays/admission-findings.relay.toml").replace(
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
        ahjo_testkit::remove_dir(self.0.parent().unwrap());
    }
}
#[test]
fn solo_lab_ledger_and_admission_findings_match_archon() {
    let invalid = ahjo_relay_model::Relay::parse(include_str!(
        "parity/runs/relays/admission-findings.relay.toml"
    ))
    .unwrap_err();
    assert_eq!(invalid.code, "invalid_definition_source");
    assert!(
        invalid.message.contains("wrong") && invalid.message.contains("claude-code"),
        "{invalid}"
    );
    let root = Scratch::new();
    let coordinator =
        Coordinator::open(&root.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let request = RunStart {
        relay: "hello".into(),
        input_card_id: "inp_hello".into(),
        expected_rev: 1,
        inputs: BTreeMap::from([("brief".into(), "hello".into())]),
        ..Default::default()
    };
    let id = coordinator.start_relay(request).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let p = coordinator.run(&id).unwrap();
        if p.r#final {
            assert_eq!(p.status, "succeeded");
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let lines = std::fs::read_to_string(root.0.join("runs").join(format!("{id}.ndjson"))).unwrap();
    let actual: Vec<Value> = lines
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
        .collect();
    let expected: Vec<Value> = include_str!("parity/runs/archon-ledgers/solo-lab.ndjson")
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(actual, expected);
    let request = RunStart {
        relay: "admission-findings".into(),
        input_card_id: "inp".into(),
        expected_rev: 1,
        inputs: BTreeMap::from([
            ("unexpected".into(), "x".into()),
            ("sketch".into(), "relative".into()),
        ]),
        ..Default::default()
    };
    let Err(AdmissionFailure::Findings(findings)) = coordinator.start_relay(request) else {
        panic!("admission did not reject")
    };
    assert!(findings.iter().any(
        |finding| finding.code == ahjo_relay_model::Code::UnsupportedStep
            && finding.card_id == "staff"
    ));
    let comparable: Vec<_> = findings
        .into_iter()
        .filter(|finding| finding.code != ahjo_relay_model::Code::UnsupportedStep)
        .collect();
    let actual = serde_json::to_value(comparable).unwrap();
    let mut expected: Value = serde_json::from_str(include_str!(
        "parity/runs/archon-ledgers/admission-findings.json"
    ))
    .unwrap();
    for finding in expected.as_array_mut().unwrap() {
        let message = match finding["code"].as_str().unwrap() {
            "invalid_seat_settings" => {
                r#"step "staff" seat "invalid" effort "ultra" is not one claude-code accepts; use low, medium, high, xhigh, max"#
            }
            "archived_saved_agent" => {
                r#"step "staff" seat "retired" uses archived saved agent "critic"; restaff it or restore its file from agents/archive"#
            }
            "unavailable_saved_agent" => {
                r#"step "staff" seat "unavailable" names unknown saved agent "unknown""#
            }
            "unstaffed_seat" => {
                r#"step "staff" seat "open" needs a harness and effort, and optionally a saved agent"#
            }
            _ => continue,
        };
        finding["message"] = message.into();
    }
    assert_eq!(actual, expected);
}
