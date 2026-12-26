//! Nobody can put the user on a gate (ahjo-9dqz): authoring, editing and
//! starting a run refuse a gate the user decides, with an error that names
//! the board and says what to do. An older board that already has one still
//! loads, saves its other edits and can lose it.
#[allow(dead_code)]
mod run_support;
use ahjo_relay_engine::{AdmissionFailure, Coordinator, LabExecutor, RunSettings, Store};
use ahjo_relay_model::{
    GateKind, GateState, GateUpdate, Precondition, RelayChange, ResumeRequest, RunStart,
};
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

/// A run of one step on such a board, cut short, goes on after a restart: it
/// never reaches the gate (ahjo-athh, from its review).
#[test]
fn one_step_on_an_older_board_goes_on_after_a_restart() {
    let dir = Scratch::new();
    std::fs::write(dir.0.join("relays/hello.relay.toml"), older_board()).unwrap();
    let open = || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)) {
                Ok(c) => return c,
                Err(error) => assert!(std::time::Instant::now() < deadline, "{error}"),
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let ends = |c: &Coordinator, id: &str| {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !c.run(id).unwrap().r#final {
            assert!(std::time::Instant::now() < deadline, "{:?}", c.run(id));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let c = open();
    let id = c
        .start_step(RunStart {
            relay: "hello".into(),
            step_id: "fmn_work".into(),
            expected_rev: 1,
            inputs: BTreeMap::from([("brief".into(), "hello".into())]),
            ..Default::default()
        })
        .unwrap();
    ends(&c, &id);
    c.shutdown(std::time::Instant::now() + std::time::Duration::from_secs(10))
        .unwrap();
    drop(c);
    // As a crash right after the start leaves it: nothing of the step yet.
    std::fs::remove_dir_all(dir.0.join("artifacts").join(&id)).unwrap();
    let ledger = dir.0.join("runs").join(format!("{id}.ndjson"));
    let written = std::fs::read_to_string(&ledger).unwrap();
    let first = written.lines().next().unwrap();
    std::fs::write(&ledger, format!("{first}\n")).unwrap();

    let c = open();
    ends(&c, &id);
    let run = c.run(&id).unwrap();
    assert_eq!(run.status, "succeeded", "{run:?}");
    let blocks: Vec<_> = (run.events.iter())
        .filter(|e| e.kind == "run_blocked")
        .map(|e| e.code.as_str())
        .collect();
    assert_eq!(blocks, ["coordinator_interrupted"]);
}

/// An older node shut down, or was aborting the run, with a gate waiting for
/// the user: its block allowed a resume that is refused. The next start says
/// so instead, once (ahjo-athh, from its second review).
#[test]
fn a_run_shut_down_at_a_user_gate_advises_no_resume() {
    for policy in ["restart", "explicit"] {
        let dir = Scratch::new();
        std::fs::write(
            dir.0.join("relays/hello.relay.toml"),
            run_support::gated_relay(
                "kinds = [\"code\"]\ncheck = \"output_contains\"\ncheck_version = \"1\"\ncheck_value = \"hello\"",
            ),
        )
        .unwrap();
        let soon = || std::time::Instant::now() + std::time::Duration::from_secs(10);
        let open =
            || Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
        let c = open();
        let id = c
            .start_relay(RunStart {
                relay: "hello".into(),
                input_card_id: "inp_hello".into(),
                expected_rev: 1,
                inputs: BTreeMap::from([("brief".into(), "hello".into())]),
                ..Default::default()
            })
            .unwrap();
        let deadline = soon();
        while !c.run(&id).unwrap().r#final {
            assert!(std::time::Instant::now() < deadline, "{:?}", c.run(&id));
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        c.shutdown(soon()).unwrap();
        drop(c);
        run_support::left_at_a_user_gate(&dir.0, &id);
        let ledger = dir.0.join("runs").join(format!("{id}.ndjson"));
        let block = serde_json::json!({"code": "coordinator_shutdown", "reason": "Ahjo shut down",
            "resume_allowed": true, "resume_policy": policy, "open_dispatches": []});
        ahjo_relay_engine::Ledger::new(&ledger, &id)
            .append(ahjo_relay_engine::RunEvent {
                kind: "run_blocked".into(),
                timestamp: "2026-12-01T00:00:00Z".into(),
                data: block.as_object().unwrap().clone(),
                ..Default::default()
            })
            .unwrap();

        let c = open();
        let run = c.run(&id).unwrap();
        assert_eq!(run.status, "blocked");
        assert_eq!(run.block_code, "invalid_gate_kind");
        assert!(!run.resume_allowed);
        let block = run
            .events
            .iter()
            .rfind(|e| e.kind == "run_blocked")
            .unwrap();
        assert_eq!(block.gate_id, "gate_review");
        let told = c.notifications(&id).unwrap();
        assert_eq!(told.len(), 1, "{told:?}");
        let told = told[0].to_string();
        assert!(told.contains("ahjo run abort"), "{told}");
        assert!(!told.contains("ahjo run resume"), "{told}");
        c.shutdown(soon()).unwrap();
        drop(c);
        let before = std::fs::read_to_string(&ledger).unwrap();
        let c = open();
        assert_eq!(std::fs::read_to_string(&ledger).unwrap(), before);
        assert_eq!(c.abort(&id, "user", "").unwrap().status, "canceled");
    }
}

/// A run an older node left waiting for the user at a gate. A restart takes
/// up what was going, but not toward such a gate: the run stays blocked,
/// says why, and is aborted.
#[test]
fn a_run_an_older_node_left_at_a_user_gate_says_why_it_does_not_go_on() {
    let dir = Scratch::new();
    std::fs::write(
        dir.0.join("relays/hello.relay.toml"),
        run_support::gated_relay(
            "kinds = [\"code\"]\ncheck = \"output_contains\"\ncheck_version = \"1\"\ncheck_value = \"hello\"",
        ),
    )
    .unwrap();
    let open = || {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            match Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)) {
                Ok(c) => return c,
                Err(error) => assert!(std::time::Instant::now() < deadline, "{error}"),
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    };
    let c = open();
    let id = c
        .start_relay(RunStart {
            relay: "hello".into(),
            input_card_id: "inp_hello".into(),
            expected_rev: 1,
            inputs: BTreeMap::from([("brief".into(), "hello".into())]),
            ..Default::default()
        })
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !c.run(&id).unwrap().r#final {
        assert!(std::time::Instant::now() < deadline, "{:?}", c.run(&id));
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    c.shutdown(std::time::Instant::now() + std::time::Duration::from_secs(10))
        .unwrap();
    drop(c);
    run_support::left_at_a_user_gate(&dir.0, &id);

    let c = open();
    let run = c.run(&id).unwrap();
    assert_eq!(run.status, "blocked");
    assert_eq!(run.block_code, "invalid_gate_kind");
    assert!(!run.resume_allowed);
    // It is blocked at the gate, which no longer waits for the user.
    assert!(run.waiting_gates.is_empty());
    let blocked = run.events.iter().find(|e| e.kind == "run_blocked").unwrap();
    assert_eq!(blocked.gate_id, "gate_review");
    assert!(!run.events.iter().any(|e| e.kind == "gate_verdict"));
    let told = c.notifications(&id).unwrap();
    assert_eq!(told.len(), 1, "{told:?}");
    let told = told[0].to_string();
    assert!(told.contains("gate_review"), "{told}");
    assert!(told.contains("ahjo run abort"), "{told}");
    // The attempt still shows what the older node asked.
    let work = &c.attempts(&id, Some("fmn_work")).unwrap().steps[0];
    assert!(work.attempts[0].verdicts[0].pending);

    // Resuming it by hand is refused the same way and writes nothing.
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
        refused.message.contains("gate_review") && refused.message.contains("ahjo run abort"),
        "{}",
        refused.message
    );
    // Nor does the next restart say it again.
    drop(c);
    let c = open();
    assert_eq!(ledger(), before);
    assert_eq!(c.abort(&id, "user", "").unwrap().status, "canceled");
}

/// A run that finished at 19d802f6, the last commit whose runs could wait at
/// a gate for the user; its files are kept as that build wrote them.
#[test]
fn a_finished_run_the_user_passed_is_still_shown_with_who_decided() {
    const RUN: &str = "run_81dc9ff27ca5eab030ce9e79b4e0a4f3";
    let root = Scratch::new();
    let runs = root.0.join("runs");
    std::fs::create_dir_all(&runs).unwrap();
    let recorded =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/passed_user_gate");
    for ending in ["ndjson", "snapshot.toml", "bindings.toml"] {
        let name = format!("{RUN}.{ending}");
        std::fs::copy(recorded.join(&name), runs.join(&name)).unwrap();
    }
    let c = Coordinator::open(&root.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();

    let run = c.run(RUN).unwrap();
    assert!(run.r#final);
    assert_eq!(run.status, "succeeded");
    let gates = c.gates(RUN).unwrap();
    assert_eq!(gates.len(), 1);
    let GateState::Answered {
        verdict,
        by,
        seat_id,
    } = &gates[0].state
    else {
        panic!("{:?}", gates[0].state);
    };
    assert_eq!(
        (verdict.as_str(), by.as_str(), seat_id.as_deref()),
        ("pass", "user", Some("seat-7"))
    );
    let attempts = c.attempts(RUN, None).unwrap();
    let verdicts = &attempts.steps[0].attempts[0].verdicts;
    assert_eq!(verdicts.len(), 1);
    assert_eq!(verdicts[0].verdict, "pass");
    assert_eq!(verdicts[0].decided_by, "user");
    assert_eq!(verdicts[0].reason.text, "Reads well");
    assert!(!verdicts[0].pending);
}
