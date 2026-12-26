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
