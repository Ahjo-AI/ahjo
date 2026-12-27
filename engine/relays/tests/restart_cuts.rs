//! A run of an agent's step, a judge's gate and a kept file, cut after any of
//! its events as a crash cuts it: the next node takes it to its end without
//! anyone, and no seat is asked twice for one attempt's work
//! (ahjo-88tt.19).
#[allow(dead_code)]
mod run_support;

use ahjo_relay_engine::{
    Coordinator, Error, ExecutionEvent, ExecutionSink, Executor, OpenDispatch, RunEvent,
    RunSettings, StepExecution, StepResult,
};
use ahjo_relay_model::{RunStart, Step};
use run_support::Scratch;
use serde_json::json;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const VERDICT: &str =
    "```ahjo-verdict\n{\"verdict\":\"pass\",\"reason\":\"good\",\"evidence\":[]}\n```";

/// Seats that work on in their sessions while no node runs: whoever takes a
/// dispatch up again gets its answer.
struct Seats {
    built: PathBuf,
}

impl Seats {
    fn answer(&self, step: &Step) -> StepResult {
        let judge = step.id == "fmn_judge";
        let output = if judge {
            json!({"text":VERDICT})
        } else {
            json!({"ref":self.built})
        };
        StepResult {
            status: "done".into(),
            text: if judge { VERDICT } else { "built" }.into(),
            outputs: (step.outputs.iter())
                .map(|port| (port.id.clone(), output.clone()))
                .collect(),
        }
    }
}

impl Executor for Seats {
    fn execute_step(
        &self,
        request: StepExecution,
        sink: ExecutionSink,
    ) -> Result<StepResult, Error> {
        let seat = &request.step.seats[0].id;
        let dispatch = format!("dsp_{}_{seat}_{}", request.run_id, request.attempt);
        let emit = |kind: &str, data: serde_json::Value| {
            sink.emit(ExecutionEvent {
                kind: kind.into(),
                seat_id: seat.clone(),
                data: data.as_object().unwrap().clone(),
            })
        };
        emit("seat_dispatch", json!({"dispatch_id":dispatch}))?;
        emit(
            "seat_result",
            json!({"dispatch_id":dispatch,"status":"ok","sentinel":{"run_id":request.run_id}}),
        )?;
        Ok(self.answer(&request.step))
    }
    fn reattach(&self, dispatch: OpenDispatch) -> Result<StepResult, Error> {
        Ok(self.answer(&dispatch.step))
    }
}

fn open(root: &Path, built: &Path) -> Coordinator {
    let seats = Seats {
        built: built.into(),
    };
    Coordinator::open(root, RunSettings::default(), Box::new(seats)).unwrap()
}

fn events(root: &Path, id: &str) -> Vec<RunEvent> {
    ahjo_relay_engine::Ledger::new(root.join("runs").join(format!("{id}.ndjson")), id)
        .read()
        .unwrap()
}

fn ended(c: &Coordinator, root: &Path, id: &str, cut: &str) -> String {
    let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
    loop {
        let run = c.run(id).unwrap();
        if run.r#final {
            return run.status;
        }
        assert!(
            Instant::now() < deadline,
            "{cut}: the run did not go on by itself: {} {:#?}",
            run.block_code,
            events(root, id).last()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A kept file is read-only, and so is its folder.
fn removable(root: &Path) {
    let made = std::process::Command::new("chmod")
        .args(["-R", "u+w"])
        .arg(root)
        .status();
    assert!(made.unwrap().success());
}

fn relay() -> String {
    let judged = run_support::gated_relay("kinds = [\"judge\"]\ncriterion = \"Is it built?\"");
    let work = judged.split("[[step]]").nth(1).unwrap();
    let work = work.split("[[end]]").next().unwrap();
    let judge = work
        .replace("fmn_work", "fmn_judge")
        .replace("seat_work", "seat_judge")
        .replace("port_in", "port_judge_in")
        .replace("port_out", "port_judge_out");
    let judged = judged.replacen(
        "label = \"Result\"",
        "label = \"Result\"\nkind = \"file\"",
        1,
    );
    format!(
        "{judged}\n[[step]]{judge}\n[[wire]]\nid = \"edge_judge\"\nfrom = \"gate_review:judge\"\nto = \"fmn_judge:port_judge_in\"\n[[wire]]\nid = \"edge_judge_return\"\nfrom = \"fmn_judge:port_judge_out\"\nto = \"gate_review:judge\"\n"
    )
}

#[test]
fn a_run_cut_after_any_event_ends_by_itself_and_repeats_no_work() {
    let whole = Scratch::new();
    std::fs::write(whole.0.join("relays/hello.relay.toml"), relay()).unwrap();
    let built = whole.0.with_file_name("built.txt");
    std::fs::write(&built, "what was built").unwrap();
    let c = open(&whole.0, &built);
    let id = c
        .start_relay(RunStart {
            relay: "hello".into(),
            input_card_id: "inp_hello".into(),
            expected_rev: 1,
            inputs: BTreeMap::from([("brief".into(), "hello".into())]),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(ended(&c, &whole.0, &id, "whole"), "succeeded");
    drop(c);
    let name = format!("runs/{id}.ndjson");
    let ledger = std::fs::read_to_string(whole.0.join(&name)).unwrap();
    let lines: Vec<_> = ledger.lines().collect();
    for kind in ["output_capture_pending", "gate_verdict"] {
        assert!(ledger.contains(kind), "no {kind} in {ledger}");
    }

    // Once more after the last cut, with the run's end already decided and
    // its cleanup under way.
    for cut in 1..=lines.len() {
        let cleaning = cut == lines.len();
        let kept = if cleaning { cut - 1 } else { cut };
        let said = format!("cut after {}", lines[kept - 1]);
        let crashed = Scratch::new();
        std::fs::remove_dir_all(&crashed.0).unwrap();
        let copied = std::process::Command::new("cp")
            .arg("-a")
            .args([&whole.0, &crashed.0])
            .status();
        assert!(copied.unwrap().success());
        std::fs::write(crashed.0.join(&name), lines[..kept].join("\n") + "\n").unwrap();
        if cleaning {
            let finishing = crashed.0.join(format!("runs/{id}.finishing.json"));
            std::fs::write(finishing, lines[kept]).unwrap();
        }
        let before = events(&crashed.0, &id);

        let c = open(&crashed.0, &built);
        assert_eq!(ended(&c, &crashed.0, &id, &said), "succeeded", "{said}");
        let events = events(&crashed.0, &id);
        for step in ["fmn_work", "fmn_judge"] {
            let count = |events: &[RunEvent], kind: &str| {
                (events.iter())
                    .filter(|e| e.kind == kind && e.card_id == step)
                    .count()
            };
            assert_eq!(count(&events, "seat_dispatch"), 1, "{step}, {said}");
            assert_eq!(count(&events, "card_output"), 1, "{step}, {said}");
        }
        let finals = events.iter().filter(|e| e.kind == "run_succeeded").count();
        assert_eq!(finals, 1, "{said}");
        assert!(events.len() > before.len());
        // Its worker may still write in the folder that goes now.
        c.shutdown(Instant::now() + Duration::from_secs(10))
            .unwrap();
        removable(&crashed.0);
    }
    removable(&whole.0);
}
