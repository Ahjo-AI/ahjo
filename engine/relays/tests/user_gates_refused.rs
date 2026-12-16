//! Nobody can put the user on a gate (ahjo-9dqz): authoring, editing and
//! starting a run refuse a gate the user decides, with an error that names
//! the board and says what to do. An older board that already has one still
//! loads, saves its other edits and can lose it.
#[allow(dead_code)]
mod run_support;
use ahjo_relay_engine::{
    AdmissionFailure, Coordinator, ExecutionSink, Executor, LabExecutor, RunSettings,
    StepExecution, StepResult, Store,
};
use ahjo_relay_model::{GateKind, GateUpdate, Precondition, RelayChange, ResumeRequest, RunStart};
use run_support::Scratch;
use std::collections::BTreeMap;

fn pre(edit: &ahjo_relay_model::Edit) -> Precondition {
    Precondition {
        rev: edit.relay.rev,
        etag: edit.etag.clone(),
    }
}

/// An older board whose one step ends at a gate the user decides.
fn older_board() -> String {
    let solo = include_str!("parity/runs/relays/solo-lab.relay.toml")
        .replace("to = \"end_done:in\"", "to = \"gate_review:in\"");
    format!(
        "{solo}\n[[gate]]\nid = \"gate_review\"\ntitle = \"Review\"\nkinds = [\"user\"]\n\n[[end]]\nid = \"end_rejected\"\ntitle = \"Rejected\"\noutcome = \"rejected\"\n\n[[wire]]\nid = \"edge_pass\"\nfrom = \"gate_review:pass\"\nto = \"end_done:in\"\n\n[[wire]]\nid = \"edge_fail\"\nfrom = \"gate_review:fail\"\nto = \"end_rejected:in\"\n"
    )
}

fn says_what_to_do(error: &ahjo_relay_engine::Error, board: &str) {
    assert_eq!(
        error.code.as_str(),
        "invalid_gate_kind",
        "{}",
        error.message
    );
    assert!(
        error.message.contains(&format!("{board:?}")),
        "{}",
        error.message
    );
    assert!(error.message.contains("Desk ask"), "{}", error.message);
}

fn gate(kinds: Vec<GateKind>) -> RelayChange {
    RelayChange::CreateGate {
        title: "Review".into(),
        kinds,
        criterion: String::new(),
        check: String::new(),
        check_version: String::new(),
        check_value: String::new(),
        files: vec![],
        x: 0,
        y: 0,
    }
}

#[test]
fn a_new_gate_cannot_put_the_user_on_it() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let created = store.create_relay("work", "Work", "").unwrap();
    let refused = store
        .patch("work", pre(&created), gate(vec![GateKind::User]), "")
        .unwrap_err();
    says_what_to_do(&refused, "work");
    let refused = store
        .patch(
            "work",
            pre(&created),
            gate(vec![GateKind::Code, GateKind::User]),
            "",
        )
        .unwrap_err();
    says_what_to_do(&refused, "work");
    let judged = store
        .patch("work", pre(&created), gate(vec![GateKind::Judge]), "")
        .unwrap();
    let id = judged.relay.gates[0].id.clone();
    let refused = store
        .patch(
            "work",
            pre(&judged),
            RelayChange::UpdateGate(GateUpdate {
                id,
                kinds: Some(vec![GateKind::User]),
                ..Default::default()
            }),
            "",
        )
        .unwrap_err();
    says_what_to_do(&refused, "work");
    let reread = store.relay_edit("work").unwrap();
    assert_eq!(reread.relay.gates[0].kinds, [GateKind::Judge]);
}

#[test]
fn a_whole_document_cannot_add_a_user_gate() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let refused = store
        .apply_document(&older_board(), false)
        .map(|_| ())
        .unwrap_err();
    says_what_to_do(&refused, "hello");
    // The board it would have replaced is as it was.
    assert!(store.relay_edit("hello").unwrap().relay.gates.is_empty());
}

#[test]
fn an_older_board_keeps_its_user_gate_through_other_edits_until_it_goes() {
    let dir = Scratch::new();
    std::fs::write(dir.0.join("relays/hello.relay.toml"), older_board()).unwrap();
    let store = Store::new(&dir.0);
    let old = store.relay_edit("hello").unwrap();
    assert_eq!(old.relay.gates[0].kinds, [GateKind::User]);
    // Another edit saves, and the whole document with the gate it had.
    let titled = store
        .patch(
            "hello",
            pre(&old),
            RelayChange::Title("Hello again".into()),
            "",
        )
        .unwrap();
    assert_eq!(titled.relay.gates[0].kinds, [GateKind::User]);
    let exported = store.export_relay("hello").unwrap();
    store.apply_document(&exported, false).unwrap();
    let kept = store.relay_edit("hello").unwrap();
    // A second gate the user decides is still refused.
    let refused = store
        .patch("hello", pre(&kept), gate(vec![GateKind::User]), "")
        .unwrap_err();
    says_what_to_do(&refused, "hello");
    // Choosing a judge takes the user off it.
    let judged = store
        .patch(
            "hello",
            pre(&kept),
            RelayChange::UpdateGate(GateUpdate {
                id: "gate_review".into(),
                kinds: Some(vec![GateKind::Judge]),
                ..Default::default()
            }),
            "",
        )
        .unwrap();
    assert_eq!(judged.relay.gates[0].kinds, [GateKind::Judge]);
}

#[test]
fn a_whole_run_on_an_older_board_with_a_user_gate_does_not_start_but_one_step_does() {
    let dir = Scratch::new();
    std::fs::write(dir.0.join("relays/hello.relay.toml"), older_board()).unwrap();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let refused = c
        .start_relay(RunStart {
            relay: "hello".into(),
            input_card_id: "inp_hello".into(),
            expected_rev: 1,
            inputs: BTreeMap::from([("brief".into(), "hello".into())]),
            ..Default::default()
        })
        .unwrap_err();
    let AdmissionFailure::Refused(error) = refused else {
        panic!("refused for another reason: {refused:?}");
    };
    assert_eq!(error.code, "invalid_gate_kind");
    let message = error.message;
    assert!(message.contains("\"hello\""), "{message}");
    assert!(message.contains("gate_review"), "{message}");
    assert!(message.contains("Desk ask"), "{message}");
    assert!(c.list(None, false).unwrap().is_empty());
    // One step alone never reaches the gate, so it still runs.
    let step = c
        .start_step(RunStart {
            relay: "hello".into(),
            step_id: "fmn_work".into(),
            expected_rev: 1,
            inputs: BTreeMap::from([("brief".into(), "hello".into())]),
            ..Default::default()
        })
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !c.run(&step).unwrap().r#final {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(c.run(&step).unwrap().status, "succeeded");
}

/// Its first step fails, as a seat that falls over does; then it works.
#[derive(Default)]
struct FailsOnce(std::sync::atomic::AtomicBool);

impl Executor for FailsOnce {
    fn execute_step(
        &self,
        request: StepExecution,
        events: ExecutionSink,
    ) -> Result<StepResult, ahjo_relay_engine::Error> {
        if !self.0.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return Err(ahjo_relay_engine::Error::new("io", "the seat fell over"));
        }
        LabExecutor.execute_step(request, events)
    }
}

#[test]
fn a_blocked_run_an_older_node_started_does_not_resume_toward_a_user_gate() {
    let dir = Scratch::new();
    std::fs::write(dir.0.join("relays/hello.relay.toml"), older_board()).unwrap();
    let c = Coordinator::open(
        &dir.0,
        RunSettings::default(),
        Box::new(FailsOnce::default()),
    )
    .unwrap();
    let id = c
        .start_relay_as_old_node(RunStart {
            relay: "hello".into(),
            input_card_id: "inp_hello".into(),
            expected_rev: 1,
            inputs: BTreeMap::from([("brief".into(), "hello".into())]),
            ..Default::default()
        })
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while c.run(&id).unwrap().status != "blocked" {
        assert!(std::time::Instant::now() < deadline, "{:?}", c.run(&id));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    // This node did not start it: an older one did, before nobody could
    // put the user on a gate.
    std::fs::remove_file(dir.0.join("runs").join(format!("{id}.old-node"))).unwrap();
    let ledger =
        || std::fs::read_to_string(dir.0.join("runs").join(format!("{id}.ndjson"))).unwrap();
    let before = ledger();
    let refused = c
        .resume(
            &id,
            ResumeRequest {
                actor: "user".into(),
                ..Default::default()
            },
        )
        .unwrap_err();
    says_what_to_do(&refused, "hello");
    assert!(
        refused.message.contains("gate_review"),
        "{}",
        refused.message
    );
    assert!(
        refused.message.contains("ahjo run abort"),
        "{}",
        refused.message
    );
    assert_eq!(ledger(), before, "a refused resume writes nothing");
    let run = c.run(&id).unwrap();
    assert_eq!(run.status, "blocked");
    assert!(run.waiting_gates.is_empty());
    // A restart is not a decision: it carries on what was going.
    c.resume(
        &id,
        ResumeRequest {
            actor: "ahjo:restart".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while c.run(&id).unwrap().waiting_gates.is_empty() {
        assert!(std::time::Instant::now() < deadline, "{:?}", c.run(&id));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}
