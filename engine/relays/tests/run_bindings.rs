use ahjo_relay_engine::{BindingsSnapshot, SavedAgentStore};
use ahjo_relay_model::{Relay, Seat, Step};
#[test]
fn frozen_bindings_reject_mutated_settings_and_agents() {
    let seat = Seat {
        id: "worker".into(),
        agent: "builder".into(),
        harness: ahjo_relay_model::Harness::OpenAiCodex,
        effort: ahjo_relay_model::Effort::Medium,
        ..Default::default()
    };
    let relay = Relay {
        id: "relay".into(),
        slug: "demo".into(),
        rev: 1,
        steps: vec![Step {
            id: "step".into(),
            seats: vec![seat.clone()],
            ..Default::default()
        }],
        ..Default::default()
    };
    let agents = SavedAgentStore::new(ahjo_testkit::fresh_dir("run-agents").join("agents"));
    let mut frozen = BindingsSnapshot::capture("run_a", &relay, "input", &agents).unwrap();
    assert!(
        frozen
            .binding(&relay, "run_a", "input", "step", &seat)
            .is_ok()
    );
    let mut changed = seat.clone();
    changed.effort = ahjo_relay_model::Effort::High;
    assert_eq!(
        frozen
            .binding(&relay, "run_a", "input", "step", &changed)
            .unwrap_err()
            .code,
        "saved_agent_snapshot_invalid"
    );
    frozen.bindings[0].agent_toml.push_str("bad");
    assert_eq!(
        frozen
            .binding(&relay, "run_a", "input", "step", &seat)
            .unwrap_err()
            .code,
        "saved_agent_snapshot_invalid"
    );
    frozen.schema = 2;
    assert!(
        frozen
            .binding(&relay, "run_a", "input", "step", &seat)
            .is_err()
    );
}

/// The bindings of a run from before 2026-12-27 also hold its code gates,
/// which nothing reads now.
#[test]
fn bindings_that_hold_code_gates_still_open() {
    let text = "schema = 7\nrun_id = \"run_a\"\nrelay_id = \"relay\"\nrelay_slug = \"demo\"\nrelay_rev = 1\ninput_card_id = \"input\"\n\n[[gate_binding]]\ngate_binding_id = \"gbd_1\"\ngate_id = \"review\"\nprofile_sha256 = \"1d73\"\n";
    let frozen: BindingsSnapshot = toml::from_str(text).unwrap();
    assert_eq!(frozen.run_id, "run_a");
}
