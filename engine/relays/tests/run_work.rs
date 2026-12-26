//! A run carries its work item end to end (#180): the reference on the run,
//! in run status and the run list; `{bead}` and `{issue}` in briefs with
//! Archon's precedence against declared inputs; and a brief's own work
//! item beside the run's.
use ahjo_relay_engine::{
    Coordinator, ExecutionSink, Executor, LabExecutor, RunSettings, StepExecution, StepResult,
};
use ahjo_relay_model::RunStart;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const BEAD: &str = "bead:n1:/work/example#ctx-12";
const ISSUE: &str = "gh:example/project#180";

/// One solo step whose brief names the run's work item every way, and
/// optionally its own; `inputs` declares the Input card's inputs.
fn relay(inputs: &str, brief_work: &str) -> String {
    let bead = if inputs.contains("name = \"bead\"") {
        "{bead}"
    } else {
        "{{bead}}"
    };
    format!(
        r#"schema = 7
id = "msn_work"
slug = "work"
title = "Work"
rev = 1

[[input_card]]
id = "inp_work"
title = "Work"
goal = "Carry the work item"
{inputs}

[[step]]
id = "fmn_work"
formation = "solo"
title = "Work"
[step.brief]
goal = "bead={bead} issue={{issue}} literal={{{{bead}}}}"
{brief_work}
[[step.input]]
id = "port_in"
label = "Input"
[[step.output]]
id = "port_out"
label = "Result"
[[step.seat]]
id = "seat_work"
label = "Worker"
harness = "openai-codex"
agent = "builder"
model = ""
effort = "medium"

[[end]]
id = "end_done"
title = "Done"
outcome = "done"

[[wire]]
id = "edge_start"
from = "inp_work:out"
to = "fmn_work:port_in"

[[wire]]
id = "edge_done"
from = "fmn_work:port_out"
to = "end_done:in"
"#
    )
}

struct Scratch(std::path::PathBuf);
impl Scratch {
    fn new(relay: &str) -> Self {
        let mut b = [0; 8];
        getrandom::fill(&mut b).unwrap();
        let p = std::env::temp_dir()
            .join(format!("ahjo-180-work-{}", u64::from_ne_bytes(b)))
            .join("relays");
        std::fs::create_dir_all(p.join("relays")).unwrap();
        std::fs::write(p.join("relays/work.relay.toml"), relay).unwrap();
        Self(p)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

/// The lab executor, keeping each step's execution as the seat would get it.
#[derive(Clone, Default)]
struct Recording(Arc<Mutex<Vec<StepExecution>>>);
impl Executor for Recording {
    fn execute_step(
        &self,
        execution: StepExecution,
        events: ExecutionSink,
    ) -> Result<StepResult, ahjo_relay_engine::Error> {
        {
            self.0.lock().unwrap().push(execution.clone());
            LabExecutor
                .execute_step(execution, events)
                .map_err(|error| error.message)
        }
        .map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
    }
}

/// Runs the relay with `work` and `inputs`; the step's execution and the
/// run's projection once final.
fn run(
    relay: &str,
    issue: &str,
    inputs: &[(&str, &str)],
) -> (StepExecution, ahjo_relay_model::RunProjection, String) {
    let dir = Scratch::new(relay);
    let recording = Recording::default();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(recording.clone())).unwrap();
    let id = c
        .start_relay(RunStart {
            relay: "work".into(),
            input_card_id: "inp_work".into(),
            expected_rev: 1,
            issue: issue.into(),
            inputs: inputs
                .iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect::<BTreeMap<_, _>>(),
            ..Default::default()
        })
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !c.run(&id).unwrap().r#final {
        assert!(Instant::now() < deadline, "run did not finish");
        std::thread::sleep(Duration::from_millis(5));
    }
    let listed = c.list(None, false).unwrap();
    assert_eq!(listed.len(), 1);
    let execution = recording.0.lock().unwrap()[0].clone();
    (execution, c.run(&id).unwrap(), listed[0].issue.clone())
}

#[test]
fn a_bead_on_the_run_fills_bead_and_issue_and_is_projected() {
    let (execution, projection, listed) = run(&relay("", ""), BEAD, &[("brief", "go")]);
    assert_eq!(projection.status, "succeeded");
    assert_eq!((projection.issue.as_str(), listed.as_str()), (BEAD, BEAD));
    assert_eq!(execution.issue, BEAD);
    assert_eq!(
        execution.step.brief.unwrap().goal,
        "bead={bead} issue=ctx-12 literal={bead}"
    );
}

#[test]
fn a_github_issue_on_the_run_fills_the_same_placeholders() {
    let (execution, projection, _) = run(&relay("", ""), ISSUE, &[("brief", "go")]);
    assert_eq!(projection.issue, ISSUE);
    assert_eq!(
        execution.step.brief.unwrap().goal,
        "bead={bead} issue=example/project#180 literal={bead}"
    );
}

#[test]
fn without_a_work_item_the_placeholders_are_empty() {
    let (execution, projection, _) = run(&relay("", ""), "", &[("brief", "go")]);
    assert_eq!(projection.issue, "");
    assert_eq!(
        execution.step.brief.unwrap().goal,
        "bead={bead} issue= literal={bead}"
    );
}

#[test]
fn a_declared_bead_input_wins_even_when_omitted() {
    let declared =
        r#"inputs = [{ name = "bead", kind = "text" }, { name = "topic", kind = "text" }]"#;
    let (execution, _, _) = run(&relay(declared, ""), BEAD, &[("bead", "chosen")]);
    assert_eq!(
        execution.step.brief.unwrap().goal,
        "bead=chosen issue=ctx-12 literal={bead}"
    );
    let (execution, _, _) = run(&relay(declared, ""), BEAD, &[("topic", "x")]);
    assert_eq!(
        execution.step.brief.unwrap().goal,
        "bead=(not supplied) issue=ctx-12 literal={bead}"
    );
    let declared = r#"inputs = [{ name = "issue", kind = "text" }]"#;
    let (execution, _, _) = run(&relay(declared, ""), ISSUE, &[]);
    assert_eq!(
        execution.step.brief.unwrap().goal,
        "bead={bead} issue=(not supplied) literal={bead}"
    );
}

#[test]
fn a_brief_names_its_own_work_item_beside_the_runs() {
    for brief_work in ["ctx-9", ISSUE, BEAD] {
        let line = format!("issue = \"{brief_work}\"");
        let (execution, _, _) = run(&relay("", &line), BEAD, &[("brief", "go")]);
        assert_eq!(execution.issue, BEAD);
        assert_eq!(execution.step.brief.unwrap().issue, brief_work);
    }
}

#[test]
fn admission_refuses_a_work_item_it_cannot_place() {
    let dir = Scratch::new(&relay("", ""));
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    for work in ["ctx-12", "owner/repo", "bead:n1:relative#ctx-1"] {
        let refused = c.start_relay(RunStart {
            relay: "work".into(),
            input_card_id: "inp_work".into(),
            expected_rev: 1,
            issue: work.into(),
            inputs: BTreeMap::from([("brief".into(), "go".into())]),
            ..Default::default()
        });
        assert!(
            matches!(
                refused,
                Err(ahjo_relay_engine::AdmissionFailure::Invalid(_))
            ),
            "{work}"
        );
    }
}

/// Fails its first step, so the run blocks and can be resumed; records
/// every execution.
#[derive(Clone, Default)]
struct FailOnce(Recording, Arc<Mutex<bool>>);
impl Executor for FailOnce {
    fn execute_step(
        &self,
        execution: StepExecution,
        events: ExecutionSink,
    ) -> Result<StepResult, ahjo_relay_engine::Error> {
        (|| -> Result<StepResult, String> {
            if !std::mem::replace(&mut *self.1.lock().unwrap(), true) {
                return Err("seat lost".into());
            }
            self.0
                .execute_step(execution, events)
                .map_err(|error| error.message)
        })()
        .map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
    }
}

fn open(dir: &Scratch, executor: FailOnce) -> Coordinator {
    // A dropped coordinator's worker may still hold the state lock briefly.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match Coordinator::open(&dir.0, RunSettings::default(), Box::new(executor.clone())) {
            Ok(c) => return c,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => panic!("open: {e}"),
        }
    }
}

fn wait_for(c: &Coordinator, id: &str, done: impl Fn(&ahjo_relay_model::RunProjection) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(&c.run(id).unwrap()) {
        assert!(Instant::now() < deadline, "run did not get there");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// A ledger written before #180 named its GitHub issue `issue` on every
/// event and in `run_started`'s data. Opening the state directory rewrites
/// it whole with the canonical reference, and the run keeps its issue in
/// status, the list and a resumed step.
#[test]
fn an_old_ledgers_issue_survives_the_upgrade_and_a_resume() {
    let dir = Scratch::new(&relay("", ""));
    let executor = FailOnce::default();
    let c = open(&dir, executor.clone());
    let id = c
        .start_relay(RunStart {
            relay: "work".into(),
            input_card_id: "inp_work".into(),
            expected_rev: 1,
            issue: ISSUE.into(),
            inputs: BTreeMap::from([("brief".into(), "go".into())]),
            ..Default::default()
        })
        .unwrap();
    wait_for(&c, &id, |p| p.status == "blocked");
    drop(c);

    // Write it back as the old code did.
    let path = dir.0.join("runs").join(format!("{id}.ndjson"));
    let old: String = std::fs::read_to_string(&path)
        .unwrap()
        .lines()
        .map(|line| {
            let mut event: serde_json::Map<String, serde_json::Value> =
                serde_json::from_str(line).unwrap();
            assert_eq!(event.remove("issue").unwrap(), ISSUE);
            event.insert("issue".into(), "example/project#180".into());
            if let Some(serde_json::Value::Object(data)) = event.get_mut("data")
                && let Some(work) = data.remove("issue")
            {
                assert_eq!(work, ISSUE);
                data.insert("issue".into(), "example/project#180".into());
            }
            serde_json::to_string(&event).unwrap() + "\n"
        })
        .collect();
    assert!(!old.contains(ISSUE));
    // A ledger from before its schema was written says none.
    let old = old.replacen(
        &format!("\"schema\":{},", ahjo_relay_engine::LEDGER_SCHEMA),
        "",
        1,
    );
    std::fs::write(&path, &old).unwrap();

    let c = open(&dir, executor.clone());
    let migrated = std::fs::read_to_string(&path).unwrap();
    for line in migrated.lines() {
        let event: serde_json::Value = serde_json::from_str(line).unwrap();
        assert!(event.get("work").is_none());
        assert_eq!(event["issue"], ISSUE);
        if event["type"] == "run_started" {
            assert!(event["data"].get("work").is_none());
            assert_eq!(event["data"]["issue"], ISSUE);
        }
    }
    assert_eq!(migrated.lines().count(), old.lines().count());
    assert_eq!(c.run(&id).unwrap().issue, ISSUE);
    assert_eq!(c.list(None, false).unwrap()[0].issue, ISSUE);
    // Opening again finds nothing to do.
    drop(c);
    let c = open(&dir, executor.clone());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), migrated);

    c.resume(&id, Default::default()).unwrap();
    wait_for(&c, &id, |p| p.r#final);
    assert_eq!(c.run(&id).unwrap().status, "succeeded");
    let execution = executor.0.0.lock().unwrap().last().unwrap().clone();
    assert_eq!(execution.issue, ISSUE);
    assert_eq!(
        execution.step.brief.unwrap().goal,
        "bead={bead} issue=example/project#180 literal={bead}"
    );
}

/// The old admission took some issues that name no GitHub issue. A ledger
/// with one is left as it was and only that run refuses to open, naming
/// it; the coordinator and its other runs carry on.
#[test]
fn an_old_ledger_whose_issue_names_nothing_fails_alone() {
    let dir = Scratch::new(&relay("", ""));
    let executor = FailOnce::default();
    let c = open(&dir, executor.clone());
    let id = c
        .start_relay(RunStart {
            relay: "work".into(),
            input_card_id: "inp_work".into(),
            expected_rev: 1,
            issue: ISSUE.into(),
            inputs: BTreeMap::from([("brief".into(), "go".into())]),
            ..Default::default()
        })
        .unwrap();
    wait_for(&c, &id, |p| p.status == "blocked");
    drop(c);

    let runs = dir.0.join("runs");
    let ledger = std::fs::read_to_string(runs.join(format!("{id}.ndjson"))).unwrap();
    let issues = [
        "example/project#0",
        "example/project#18446744073709551616",
        "-x/ahjo#1",
    ];
    let old: Vec<(String, String)> = issues
        .iter()
        .enumerate()
        .map(|(n, issue)| {
            let old_id = format!("run_old{n}");
            let text = ledger
                .replace(&id, &old_id)
                .replace(
                    &format!("\"issue\":\"{ISSUE}\""),
                    &format!("\"issue\":\"{issue}\""),
                )
                .replacen(
                    &format!("\"schema\":{},", ahjo_relay_engine::LEDGER_SCHEMA),
                    "",
                    1,
                );
            assert!(!text.contains(ISSUE));
            std::fs::write(runs.join(format!("{old_id}.ndjson")), &text).unwrap();
            (old_id, text)
        })
        .collect();

    let c = open(&dir, executor);
    assert_eq!(c.run(&id).unwrap().issue, ISSUE);
    assert_eq!(c.list(None, false).unwrap().len(), 1);
    for ((old_id, text), issue) in old.iter().zip(issues) {
        let refused = c.run(old_id).unwrap_err().to_string();
        let told = format!("{old_id}.ndjson, line 1: its issue is not the full name of one.");
        assert!(refused.contains(&told), "{refused}");
        // A chat can read this, so it does not quote the file (ahjo-cr70).
        assert!(!refused.contains(issue), "{refused}");
        assert!(c.resume(old_id, Default::default()).is_err());
        let kept = std::fs::read_to_string(runs.join(format!("{old_id}.ndjson"))).unwrap();
        assert_eq!(&kept, text, "left as it was");
    }
    c.resume(&id, Default::default()).unwrap();
    wait_for(&c, &id, |p| p.r#final);
}
