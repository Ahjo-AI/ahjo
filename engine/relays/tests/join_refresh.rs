//! A check step joins a gate's pass and a review of the same work, and a
//! later gate sends the work back (ahjo-tfhu, seen in the verified-change
//! relay rev 2). After the send-back the gate's pass reaches the check at
//! once and the review later: the check waits for the new review instead of
//! starting on the new report beside the old review.
#[allow(dead_code)]
mod run_support;
use ahjo_relay_engine::{
    Coordinator, ExecutionSink, Executor, LabExecutor, RunSettings, StepExecution, StepResult,
};
use ahjo_relay_model::{RunProjection, RunStart};
use run_support::Scratch;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

fn step(id: &str, inputs: &[&str]) -> String {
    let mut text = format!(
        "[[step]]\nid = \"{id}\"\nformation = \"solo\"\ntitle = \"{id}\"\n[step.brief]\ngoal = \"Do {id}.\"\n"
    );
    for input in inputs {
        text += &format!("[[step.input]]\nid = \"{input}\"\nlabel = \"{input}\"\n");
    }
    text + &format!(
        "[[step.output]]\nid = \"out\"\nlabel = \"Result\"\n[[step.seat]]\nid = \"seat_{id}\"\nlabel = \"Seat\"\nagent = \"builder\"\nharness = \"openai-codex\"\nmodel = \"\"\neffort = \"medium\"\n\n"
    )
}

fn wire(id: &str, from: &str, to: &str) -> String {
    format!("[[wire]]\nid = \"{id}\"\nfrom = \"{from}\"\nto = \"{to}\"\n\n")
}

/// The owner's report goes to a gate, whose pass feeds both the review and
/// the check; the review feeds the check too, and the final gate sends the
/// work back to the owner. The check is listed before the review, so it is
/// considered first when the gate's pass lands.
fn refresh_relay() -> String {
    let mut relay = String::from(
        "schema = 5\nid = \"msn_refresh\"\nslug = \"hello\"\ntitle = \"Refresh\"\nrev = 1\n\n[[input_card]]\nid = \"inp_hello\"\ntitle = \"Change\"\ngoal = \"Change it\"\n\n",
    );
    relay += &step("owner", &["in"]);
    relay += &step("check", &["report", "review"]);
    relay += &step("review", &["in"]);
    relay += "[[gate]]\nid = \"gate_ready\"\ntitle = \"Ready?\"\nkinds = [\"judge\"]\ncriterion = \"Ready\"\n\n";
    relay += "[[gate]]\nid = \"gate_final\"\ntitle = \"Good?\"\nkinds = [\"judge\"]\ncriterion = \"Good\"\n\n";
    relay += "[[end]]\nid = \"end_done\"\ntitle = \"Done\"\noutcome = \"done\"\n\n";
    relay += &wire("w_in", "inp_hello:out", "owner:in");
    relay += &wire("w_owner", "owner:out", "gate_ready:in");
    relay += &wire("w_redo", "gate_ready:fail", "owner:in");
    relay += &wire("w_review", "gate_ready:pass", "review:in");
    relay += &wire("w_report", "gate_ready:pass", "check:report");
    relay += &wire("w_reviewed", "review:out", "check:review");
    relay += &wire("w_check", "check:out", "gate_final:in");
    relay += &wire("w_back", "gate_final:fail", "owner:in");
    relay += &wire("w_done", "gate_final:pass", "end_done:in");
    relay += &step("judge_ready", &["in"]);
    relay += &step("judge_final", &["in"]);
    relay += &wire("w_judge_ready", "gate_ready:judge", "judge_ready:in");
    relay += &wire("w_judged_ready", "judge_ready:out", "gate_ready:judge");
    relay += &wire("w_judge_final", "gate_final:judge", "judge_final:in");
    relay += &wire("w_judged_final", "judge_final:out", "gate_final:judge");
    relay
}

/// Each step answers "<step> <attempt>" and remembers the input text its
/// attempt was given.
/// A judge step (`judge_…`) answers with the next verdict of its script.
#[derive(Clone, Default)]
struct Recorded(Arc<Mutex<Vec<(String, i64, String)>>>, Verdicts);

type Verdicts = Arc<Mutex<BTreeMap<String, Vec<(&'static str, &'static str)>>>>;

impl Executor for Recorded {
    fn execute_step(
        &self,
        request: StepExecution,
        events: ExecutionSink,
    ) -> Result<StepResult, ahjo_relay_engine::Error> {
        if request.step.id.starts_with("judge_") {
            let (verdict, reason) = (self.1.lock().unwrap())
                .get_mut(&request.step.id)
                .filter(|script| !script.is_empty())
                .map(|script| script.remove(0))
                .unwrap_or_else(|| panic!("{} has no verdict left", request.step.id));
            let text = format!(
                "```ahjo-verdict\n{}\n```",
                serde_json::json!({"verdict": verdict, "reason": reason, "evidence": []})
            );
            let mut result = LabExecutor.execute_step(request, events)?;
            result.text.clone_from(&text);
            for value in result.outputs.values_mut() {
                value["text"] = text.clone().into();
            }
            return Ok(result);
        }
        let text = format!("{} {}", request.step.id, request.attempt);
        // The second review takes a while, as a real review does: without
        // the hold the check starts meanwhile on the first review.
        if request.step.id == "review" && request.attempt == 2 {
            std::thread::sleep(Duration::from_millis(400));
        }
        (self.0.lock().unwrap()).push((
            request.step.id.clone(),
            request.attempt,
            request.input_text.clone(),
        ));
        let mut result = LabExecutor.execute_step(request, events)?;
        result.text.clone_from(&text);
        for value in result.outputs.values_mut() {
            value["text"] = text.clone().into();
        }
        Ok(result)
    }
}

struct Run {
    root: Scratch,
    c: Coordinator,
    id: String,
    seen: Recorded,
}

impl Run {
    fn start() -> Self {
        let root = Scratch::new();
        let place = root.0.join("folder");
        std::fs::create_dir(&place).unwrap();
        std::fs::write(root.0.join("relays/hello.relay.toml"), refresh_relay()).unwrap();
        let seen = Recorded::default();
        (seen.1.lock().unwrap()).extend([
            ("judge_ready".into(), vec![("pass", ""), ("pass", "")]),
            (
                "judge_final".into(),
                vec![("fail", "the change misses a case"), ("pass", "")],
            ),
        ]);
        let c = Coordinator::open(&root.0, RunSettings::default(), Box::new(seen.clone())).unwrap();
        let id = c
            .start_relay(RunStart {
                relay: "hello".into(),
                input_card_id: "inp_hello".into(),
                expected_rev: 1,
                cwd: place.to_string_lossy().into_owned(),
                inputs: BTreeMap::from([("brief".into(), "the feature".into())]),
                ..Default::default()
            })
            .unwrap_or_else(|e| panic!("start: {e:?}"));
        Run { root, c, id, seen }
    }

    fn ledger(&self) -> String {
        std::fs::read_to_string(self.root.0.join("runs").join(format!("{}.ndjson", self.id)))
            .unwrap()
    }

    /// Wait until the run is final, blocked, or waiting on the gate.
    fn settle(&self) -> RunProjection {
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let p = self.c.run(&self.id).unwrap();
            if p.r#final || p.status == "blocked" || !p.waiting_gates.is_empty() {
                return p;
            }
            assert!(
                Instant::now() < deadline,
                "run did not settle:\n{}",
                self.ledger()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The attempts each step ran, in the order they started.
    fn attempts(&self) -> Vec<(String, i64)> {
        (self.seen.0.lock().unwrap().iter())
            .filter(|(step, _, _)| !step.starts_with("judge_"))
            .map(|(step, attempt, _)| (step.clone(), *attempt))
            .collect()
    }

    fn input_of(&self, step: &str, attempt: i64) -> String {
        (self.seen.0.lock().unwrap().iter())
            .find(|(s, a, _)| s == step && *a == attempt)
            .map(|(_, _, text)| text.clone())
            .unwrap_or_else(|| panic!("{step} attempt {attempt} never ran:\n{}", self.ledger()))
    }
}

#[test]
fn a_join_waits_for_the_input_a_send_back_is_refreshing() {
    let run = Run::start();
    let done = run.settle();
    assert_eq!(done.status, "succeeded", "{}", run.ledger());
    // The check ran once per report, never on a mix of old and new.
    let checks: Vec<_> = (run.attempts().into_iter())
        .filter(|(step, _)| step == "check")
        .collect();
    assert_eq!(
        checks,
        [("check".to_string(), 1), ("check".to_string(), 2)],
        "{}",
        run.ledger()
    );
    let second = run.input_of("check", 2);
    assert!(second.contains("owner 2"), "{second}");
    assert!(second.contains("review 2"), "{second}");
    assert!(!second.contains("review 1"), "{second}");
}
