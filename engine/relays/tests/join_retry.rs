//! A join step under a judged gate: plan, then backend and frontend side by
//! side, then a merge step that joins them, then the gate. Where the gate's
//! reject leads decides whether the merge ever runs.
#[allow(dead_code)]
mod run_support;
use ahjo_relay_engine::{
    AdmissionFailure, Coordinator, ExecutionSink, Executor, LabExecutor, RunSettings,
    StepExecution, StepResult,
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

/// T5's relay: the merge step joins `be` and `fe`, and the gate's reject
/// goes back to `merge:{reject_into}`; with `back` the merge has a third
/// input that only the reject feeds.
fn fan_out(reject_into: &str) -> String {
    let mut merge_inputs = vec!["be", "fe"];
    if reject_into == "back" {
        merge_inputs.push("back");
    }
    let mut relay = String::from(
        "schema = 5\nid = \"msn_fan\"\nslug = \"hello\"\ntitle = \"Fan out\"\nrev = 1\n\n[[input_card]]\nid = \"inp_hello\"\ntitle = \"Feature\"\ngoal = \"Build it\"\n\n",
    );
    relay += &step("plan", &["in"]);
    relay += &step("backend", &["in"]);
    relay += &step("frontend", &["in"]);
    relay += &step("merge", &merge_inputs);
    relay += &step("judge_gate", &["in"]);
    relay += "[[gate]]\nid = \"gate_user\"\ntitle = \"Approved?\"\nkinds = [\"judge\"]\ncriterion = \"It works\"\n\n[[end]]\nid = \"end_done\"\ntitle = \"Done\"\noutcome = \"done\"\n\n";
    relay += &wire("w_in", "inp_hello:out", "plan:in");
    relay += &wire("w_be", "plan:out", "backend:in");
    relay += &wire("w_fe", "plan:out", "frontend:in");
    relay += &wire("w_be_merge", "backend:out", "merge:be");
    relay += &wire("w_fe_merge", "frontend:out", "merge:fe");
    relay += &wire("w_merge_gate", "merge:out", "gate_user:in");
    relay += &wire("w_back", "gate_user:fail", &format!("merge:{reject_into}"));
    relay += &wire("w_done", "gate_user:pass", "end_done:in");
    relay += &wire("w_judge", "gate_user:judge", "judge_gate:in");
    relay += &wire("w_judged", "judge_gate:out", "gate_user:judge");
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
    fn start(reject_into: &str, verdicts: &[(&'static str, &'static str)]) -> Self {
        let root = Scratch::new();
        let place = root.0.join("folder");
        std::fs::create_dir(&place).unwrap();
        std::fs::write(root.0.join("relays/hello.relay.toml"), fan_out(reject_into)).unwrap();
        let seen = Recorded::default();
        (seen.1.lock().unwrap()).insert("judge_gate".into(), verdicts.to_vec());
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

fn ran(steps: &[(&str, i64)]) -> Vec<(String, i64)> {
    let mut steps: Vec<_> = steps.iter().map(|(s, a)| (s.to_string(), *a)).collect();
    // Backend and frontend start in either order.
    steps.sort();
    steps
}

fn sorted(mut steps: Vec<(String, i64)>) -> Vec<(String, i64)> {
    steps.sort();
    steps
}

#[test]
fn a_rejected_join_runs_again_on_the_reason_and_the_inputs_it_already_had() {
    let run = Run::start("be", &[("fail", "the button does nothing"), ("pass", "")]);
    let done = run.settle();
    assert_eq!(done.status, "succeeded", "{}", run.ledger());
    // Only the merge ran again: plan, backend and frontend did not.
    assert_eq!(
        sorted(run.attempts()),
        ran(&[
            ("backend", 1),
            ("frontend", 1),
            ("merge", 1),
            ("merge", 2),
            ("plan", 1)
        ])
    );
    let retry = run.input_of("merge", 2);
    assert!(retry.contains("the button does nothing"), "{retry}");
    // The reject arrives on "be" with the merge's rejected work, and the
    // frontend result it already had is given again.
    assert!(retry.contains("merge 1"), "{retry}");
    assert!(retry.contains("frontend 1"), "{retry}");
}

/// Before validation knew this shape, such a run did plan, backend and
/// frontend, then stopped blocked (`reachable_card_starved`) with the merge
/// waiting on "back" and nothing to resume; now it does not start.
#[test]
fn a_join_input_only_the_gates_reject_feeds_is_refused_before_the_run() {
    let root = Scratch::new();
    std::fs::create_dir(root.0.join("folder")).unwrap();
    std::fs::write(root.0.join("relays/hello.relay.toml"), fan_out("back")).unwrap();
    let seen = Recorded::default();
    let c = Coordinator::open(&root.0, RunSettings::default(), Box::new(seen.clone())).unwrap();
    let refused = c
        .start_relay(RunStart {
            relay: "hello".into(),
            input_card_id: "inp_hello".into(),
            expected_rev: 1,
            cwd: root.0.join("folder").to_string_lossy().into_owned(),
            inputs: BTreeMap::from([("brief".into(), "the feature".into())]),
            ..Default::default()
        })
        .unwrap_err();
    let AdmissionFailure::Findings(findings) = refused else {
        panic!("refused for another reason: {refused:?}");
    };
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].code.as_str(), "input_without_producer");
    assert_eq!(findings[0].card_id, "merge");
    assert!(
        (findings[0].message).contains("fed only by the fail route of \"Approved?\""),
        "{}",
        findings[0].message
    );
    assert!(seen.0.lock().unwrap().is_empty());
}
