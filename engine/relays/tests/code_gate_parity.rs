#[allow(dead_code)]
mod run_support;
use ahjo_relay_engine::{Coordinator, LabExecutor, RunSettings};
use ahjo_relay_model::RunStart;
use run_support::{Scratch, gated_relay, normalized_ledger};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[test]
fn code_check_contains_matches_archon_ledger() {
    let root = Scratch::new();
    let relay = gated_relay(
        "kinds = [\"code\"]\ncheck = \"output_contains\"\ncheck_version = \"1\"\ncheck_value = \"hello\"",
    );
    std::fs::write(root.0.join("relays/hello.relay.toml"), relay).unwrap();
    let c = Coordinator::open(&root.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c
        .start_relay(RunStart {
            relay: "hello".into(),
            input_card_id: "inp_hello".into(),
            expected_rev: 1,
            inputs: BTreeMap::from([("brief".into(), "hello".into())]),
            ..Default::default()
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let p = c.run(&id).unwrap();
        if p.r#final || p.status == "blocked" {
            assert_eq!(p.status, "succeeded");
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let expected: Vec<Value> =
        include_str!("parity/runs/archon-ledgers/code-check-contains.ndjson")
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
    assert_eq!(normalized_ledger(&root, &id), expected);
    run_support::assert_payload_parity(
        &root,
        &id,
        include_str!("parity/runs/archon-ledgers/code-check-contains.payload.ndjson"),
    );
}

#[test]
fn a_tampered_code_result_cannot_accept_a_user_verdict() {
    let root = Scratch::new();
    let relay = gated_relay(
        "kinds = [\"code\", \"user\"]\ncheck = \"output_contains\"\ncheck_version = \"1\"\ncheck_value = \"hello\"",
    );
    std::fs::write(root.0.join("relays/hello.relay.toml"), relay).unwrap();
    let c = Coordinator::open(&root.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c
        .start_relay_as_old_node(RunStart {
            relay: "hello".into(),
            input_card_id: "inp_hello".into(),
            expected_rev: 1,
            inputs: BTreeMap::from([("brief".into(), "hello".into())]),
            ..Default::default()
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let seq = loop {
        let p = c.run(&id).unwrap();
        if let Some(gate) = p.waiting_gates.first() {
            break gate.requested_seq;
        }
        assert!(p.status != "blocked" && Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    };
    // The run's worker reads and checks the ledger once more after the gate
    // shows as waiting; tampered under it, the run blocks itself. Stop it
    // first, so only the verdict reads the tampered ledger.
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
    let path = root.0.join("runs").join(format!("{id}.ndjson"));
    let original = std::fs::read_to_string(&path).unwrap();
    let altered = original
        .lines()
        .map(|line| {
            let mut event: Value = serde_json::from_str(line).unwrap();
            if event["type"] == "gate_kind_result" {
                event["data"]["reason"] = "forged".into();
            }
            serde_json::to_string(&event).unwrap()
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    std::fs::write(&path, altered).unwrap();
    let verdict = || {
        c.record_verdict(
            &id,
            "gate_review",
            ahjo_relay_model::UserVerdict {
                requested_seq: seq,
                verdict: "pass".into(),
                ..Default::default()
            },
        )
    };
    assert!(verdict().is_err());
    assert!(
        !std::fs::read_to_string(&path)
            .unwrap()
            .contains("user_verdict_recorded")
    );
    // An input that cannot be read is refused by its line, without a word
    // of it: a chat may read the refusal.
    let mut line = 0;
    let damaged: String = original
        .lines()
        .enumerate()
        .map(|(i, text)| {
            let mut event: Value = serde_json::from_str(text).unwrap();
            if event["type"] == "gate_evaluating" || event["type"] == "gate_kind_result" {
                event["data"]["input_ref"] = "private".into();
                line = i + 1;
            }
            format!("{event}\n")
        })
        .collect();
    std::fs::write(&path, damaged).unwrap();
    let said = verdict().unwrap_err().to_string();
    assert!(!said.contains("private"), "{said}");
    assert!(
        said.contains(&format!("{id}.ndjson, line {line}: ")),
        "{said}"
    );
    // The same verdict on the ledger as the run wrote it is taken: the
    // tampering, not the stop, refused it.
    std::fs::write(&path, original).unwrap();
    verdict().unwrap();
    assert!(
        std::fs::read_to_string(&path)
            .unwrap()
            .contains("user_verdict_recorded")
    );
}

#[test]
fn mixed_code_and_user_gate_preserves_its_durable_code_result() {
    let root = Scratch::new();
    let relay = gated_relay(
        "kinds = [\"code\", \"user\"]\ncheck = \"output_contains\"\ncheck_version = \"1\"\ncheck_value = \"hello\"",
    );
    std::fs::write(root.0.join("relays/hello.relay.toml"), relay).unwrap();
    let c = Coordinator::open(&root.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c
        .start_relay_as_old_node(RunStart {
            relay: "hello".into(),
            input_card_id: "inp_hello".into(),
            expected_rev: 1,
            inputs: BTreeMap::from([("brief".into(), "hello".into())]),
            ..Default::default()
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let requested = loop {
        let p = c.run(&id).unwrap();
        if let Some(gate) = p.waiting_gates.first() {
            break gate.requested_seq;
        }
        assert!(p.status != "blocked" && Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    };
    c.record_verdict(
        &id,
        "gate_review",
        ahjo_relay_model::UserVerdict {
            requested_seq: requested,
            verdict: "pass".into(),
            reason: "approved".into(),
            ..Default::default()
        },
    )
    .unwrap();
    loop {
        let p = c.run(&id).unwrap();
        if p.r#final || p.status == "blocked" {
            assert_eq!(p.status, "succeeded");
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let events: Vec<Value> =
        std::fs::read_to_string(root.0.join("runs").join(format!("{id}.ndjson")))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
    let code = events
        .iter()
        .find(|event| event["type"] == "gate_kind_result")
        .unwrap();
    let verdict = events
        .iter()
        .find(|event| event["type"] == "gate_verdict")
        .unwrap();
    assert_eq!(verdict["data"]["kind_result_seqs"]["code"], code["seq"]);
    assert_eq!(verdict["data"]["code_verdict"], "pass");
    assert_eq!(verdict["data"]["per_kind"]["user"], "pass");
    assert_eq!(verdict["data"]["evidence"], code["data"]["evidence"]);
}

#[test]
fn starved_join_blocks_without_allowing_resume() {
    let root = Scratch::new();
    let solo = include_str!("parity/runs/relays/solo-lab.relay.toml");
    let join = solo
        .split("[[step]]")
        .nth(1)
        .unwrap()
        .split("[[end]]")
        .next()
        .unwrap()
        .replace("fmn_work", "fmn_join")
        .replace("seat_work", "seat_join")
        .replace(
            "[[step.output]]",
            "[[step.input]]\nid = \"port_second\"\nlabel = \"Second\"\n[[step.output]]",
        );
    let relay = gated_relay("kinds = [\"code\"]\ncheck = \"output_contains\"\ncheck_version = \"1\"\ncheck_value = \"hello\"").replace("to = \"end_rejected:in\"", "to = \"fmn_join:port_second\"");
    let relay = format!(
        "{relay}\n[[step]]{join}\n[[wire]]\nid = \"edge_join_input\"\nfrom = \"fmn_work:port_out\"\nto = \"fmn_join:port_in\"\n[[wire]]\nid = \"edge_join_done\"\nfrom = \"fmn_join:port_out\"\nto = \"end_done:in\"\n"
    );
    std::fs::write(root.0.join("relays/hello.relay.toml"), relay).unwrap();
    let c = Coordinator::open(&root.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c
        .start_relay(RunStart {
            relay: "hello".into(),
            input_card_id: "inp_hello".into(),
            expected_rev: 1,
            inputs: BTreeMap::from([("brief".into(), "hello".into())]),
            ..Default::default()
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let p = c.run(&id).unwrap();
        if p.r#final || p.status == "blocked" {
            assert_eq!(p.status, "blocked");
            assert_eq!(p.block_code, "reachable_card_starved");
            assert!(!p.resume_allowed);
            assert!(
                !p.events
                    .iter()
                    .any(|e| e.kind == "card_started" && e.card_id == "fmn_join")
            );
            let expected: Vec<Value> =
                include_str!("parity/runs/archon-ledgers/starved-join.ndjson")
                    .lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect();
            assert_eq!(normalized_ledger(&root, &id), expected);
            run_support::assert_payload_parity(
                &root,
                &id,
                include_str!("parity/runs/archon-ledgers/starved-join.payload.ndjson"),
            );
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
}
