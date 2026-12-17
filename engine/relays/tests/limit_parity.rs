//! Limit cards and Best of N, ported from Archon's `limit_card_test.go`,
//! `run_limit_fail_test.go` and `run_pick_test.go` (example/project#233).
#[allow(dead_code)]
mod run_support;
use ahjo_relay_engine::{
    Coordinator, ExecutionEvent, ExecutionSink, Executor, LabExecutor, OpenDispatch, RunSettings,
    StepExecution, StepResult,
};
use ahjo_relay_model::{ResumeRequest, RunProjection, RunStart, UserPick, UserVerdict};
use run_support::Scratch;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, HashMap},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// A real folder run whose judges inspect the attempt directories they were
/// given. The shared record lets the test check what downstream steps saw.
#[derive(Clone)]
struct FolderExecutor {
    workspace: PathBuf,
    conflict: bool,
    pass_retry: bool,
    calls: Arc<Mutex<Vec<(String, i64, PathBuf)>>>,
    compared: Arc<Mutex<Vec<(PathBuf, String)>>>,
}

impl FolderExecutor {
    fn new(workspace: PathBuf, conflict: bool, pass_retry: bool) -> Self {
        Self {
            workspace,
            conflict,
            pass_retry,
            calls: Arc::new(Mutex::new(Vec::new())),
            compared: Arc::new(Mutex::new(Vec::new())),
        }
    }
}

impl Executor for FolderExecutor {
    fn execute_step(
        &self,
        request: StepExecution,
        events: ExecutionSink,
    ) -> Result<StepResult, ahjo_relay_engine::Error> {
        let run = || -> Result<StepResult, String> {
            let node = request.step.id.as_str();
            self.calls.lock().unwrap().push((
                node.to_owned(),
                request.attempt,
                request.cwd.clone(),
            ));
            let text = match node {
                "fmn_work" => {
                    let seed = std::fs::read_to_string(request.cwd.join("draft.txt"))
                        .map_err(|e| e.to_string())?;
                    let expected = if request.attempt == 1 {
                        "original"
                    } else {
                        "attempt 1"
                    };
                    if seed != expected {
                        return Err(format!("attempt {} saw {seed:?}", request.attempt));
                    }
                    if request.cwd.join("delete.txt").exists() != (request.attempt == 1) {
                        return Err("the retry did not retain the first attempt's deletion".into());
                    }
                    std::fs::write(
                        request.cwd.join("draft.txt"),
                        format!("attempt {}", request.attempt),
                    )
                    .map_err(|e| e.to_string())?;
                    if request.attempt == 1 {
                        std::fs::remove_file(request.cwd.join("delete.txt"))
                            .map_err(|e| e.to_string())?;
                    }
                    format!("draft {}", request.attempt)
                }
                "fmn_j1" => "review".into(),
                "fmn_j2" if !request.pick_attempts.is_empty() => {
                    let mut compared = Vec::new();
                    let mut candidate = None;
                    for line in request.input_text.lines() {
                        if let Some(number) = line
                            .strip_prefix("attempt ")
                            .and_then(|text| text.parse::<i64>().ok())
                            && let Some(missing) = candidate.replace(number)
                        {
                            return Err(format!("attempt {missing} has no workspace"));
                        }
                        let Some(path) = line.strip_prefix("attempt workspace: ") else {
                            continue;
                        };
                        let number = candidate.take().ok_or("workspace has no attempt number")?;
                        let path = PathBuf::from(path);
                        if !path.is_absolute() {
                            return Err(format!("attempt {number} path is not absolute"));
                        }
                        let bytes = std::fs::read_to_string(path.join("draft.txt"))
                            .map_err(|e| e.to_string())?;
                        if bytes != format!("attempt {number}") {
                            return Err(format!("attempt {number} contains {bytes:?}"));
                        }
                        compared.push((path, bytes));
                    }
                    if compared.len() != 2 || candidate.is_some() {
                        return Err(format!("picker saw {} workspaces", compared.len()));
                    }
                    *self.compared.lock().unwrap() = compared;
                    if self.conflict {
                        std::fs::write(self.workspace.join("draft.txt"), "outside change")
                            .map_err(|e| e.to_string())?;
                        std::fs::write(self.workspace.join("other.txt"), "new outside file")
                            .map_err(|e| e.to_string())?;
                    }
                    pick_block(1, "first has the desired deletion", &[])
                }
                "fmn_j2" => {
                    if self.pass_retry && request.attempt == 2 {
                        verdict("pass", "second draft accepted")
                    } else {
                        verdict("fail", "try again")
                    }
                }
                "fmn_ship" => {
                    if request.cwd == self.workspace {
                        return Err("shipping step was not isolated from the run folder".into());
                    }
                    let draft = std::fs::read_to_string(request.cwd.join("draft.txt"))
                        .map_err(|e| e.to_string())?;
                    let expected = if self.pass_retry {
                        "attempt 2"
                    } else {
                        "attempt 1"
                    };
                    if draft != expected {
                        return Err(format!("downstream saw {draft:?}, expected {expected:?}"));
                    }
                    if !self.pass_retry && request.cwd.join("delete.txt").exists() {
                        return Err("selected deletion was not published".into());
                    }
                    "shipped".into()
                }
                _ => return Err(format!("unexpected step {node}")),
            };
            let mut result = LabExecutor
                .execute_step(request, events)
                .map_err(|e| e.message)?;
            result.text.clone_from(&text);
            for output in result.outputs.values_mut() {
                output["text"] = text.clone().into();
            }
            Ok(result)
        };
        run().map_err(|message| ahjo_relay_engine::Error::new("executor_error", message))
    }
}

fn folder_run(conflict: bool, pass_retry: bool) -> (Run, FolderExecutor, PathBuf) {
    folder_run_with_keep(conflict, pass_retry, false)
}

fn folder_run_with_keep(
    conflict: bool,
    pass_retry: bool,
    keep_sessions: bool,
) -> (Run, FolderExecutor, PathBuf) {
    let root = Scratch::new();
    let workspace = root.0.join("chosen folder");
    std::fs::create_dir(&workspace).unwrap();
    std::fs::write(workspace.join("draft.txt"), "original").unwrap();
    std::fs::write(workspace.join("delete.txt"), "keep until picked").unwrap();
    let card = if pass_retry {
        work_card("attempts = 3")
    } else {
        work_card("attempts = 2\nwhen_spent = \"best\"")
    };
    let relay = pick_relay("[\"judge\"]", "Draft.", &card);
    std::fs::write(root.0.join("relays/hello.relay.toml"), relay).unwrap();
    let lab = FolderExecutor::new(workspace.clone(), conflict, pass_retry);
    let c = Coordinator::open(&root.0, RunSettings::default(), Box::new(lab.clone())).unwrap();
    let id = c
        .start_relay(RunStart {
            relay: "hello".into(),
            input_card_id: "inp_hello".into(),
            expected_rev: 1,
            cwd: workspace.to_string_lossy().into_owned(),
            keep_sessions,
            inputs: BTreeMap::from([("brief".into(), "the task".into())]),
            ..Default::default()
        })
        .unwrap_or_else(|e| panic!("start: {e:?}"));
    (Run { root, c, id }, lab, workspace)
}

fn workspaces(lab: &FolderExecutor) -> Vec<PathBuf> {
    lab.calls
        .lock()
        .unwrap()
        .iter()
        .filter(|(node, _, _)| node == "fmn_work")
        .map(|(_, _, path)| path.clone())
        .collect()
}

#[test]
fn folder_pick_compares_own_files_and_publishes_the_winners_deletion() {
    let (run, lab, workspace) = folder_run(false, false);
    let projection = run.settle();
    assert_eq!(projection.status, "picked", "{}", run.ledger_text());
    let paths = workspaces(&lab);
    assert_eq!(paths.len(), 2);
    assert_eq!(paths[0], paths[1]);
    assert!(
        paths
            .iter()
            .all(|path| path != &workspace && !path.exists())
    );
    let compared = lab.compared.lock().unwrap();
    assert_eq!(compared.len(), 2);
    assert_ne!(compared[0].0, compared[1].0);
    assert_ne!(compared[0].0, paths[0]);
    assert_eq!(compared[0].1, "attempt 1");
    assert_eq!(compared[1].1, "attempt 2");
    assert_eq!(
        std::fs::read_to_string(workspace.join("draft.txt")).unwrap(),
        "attempt 1"
    );
    assert!(!workspace.join("delete.txt").exists());
}

#[test]
fn folder_pick_refuses_changes_since_the_snapshot_and_can_resume() {
    let (run, lab, workspace) = folder_run(true, false);
    let projection = run.settle();
    assert_eq!(projection.status, "blocked", "{}", run.ledger_text());
    assert_eq!(
        projection.block_code,
        "folder_workspace_conflict",
        "{}",
        run.ledger_text()
    );
    assert!(projection.resume_allowed);
    let blocked = run.of_type("run_blocked");
    let reason = blocked.last().unwrap()["data"]["reason"].as_str().unwrap();
    assert!(
        reason.contains("draft.txt") && reason.contains("other.txt"),
        "{reason}"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.join("draft.txt")).unwrap(),
        "outside change"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.join("other.txt")).unwrap(),
        "new outside file"
    );
    assert_eq!(
        std::fs::read_to_string(workspace.join("delete.txt")).unwrap(),
        "keep until picked"
    );
    let paths = workspaces(&lab);
    assert_eq!(paths.len(), 2);
    assert!(paths.iter().all(|path| path.exists()));
    assert!(
        !lab.calls
            .lock()
            .unwrap()
            .iter()
            .any(|(node, _, _)| node == "fmn_ship")
    );

    std::fs::write(workspace.join("draft.txt"), "original").unwrap();
    std::fs::remove_file(workspace.join("other.txt")).unwrap();
    run.resume(resume_with(false, false)).unwrap();
    assert_eq!(run.settle().status, "picked", "{}", run.ledger_text());
    assert_eq!(
        std::fs::read_to_string(workspace.join("draft.txt")).unwrap(),
        "attempt 1"
    );
    assert!(!workspace.join("delete.txt").exists());
    assert!(paths.iter().all(|path| !path.exists()));
    assert_eq!(
        lab.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|(node, _, _)| node == "fmn_j2")
            .count(),
        3
    );
}

#[test]
fn folder_retry_that_passes_publishes_that_attempt() {
    let (run, lab, workspace) = folder_run(false, true);
    assert_eq!(run.settle().status, "succeeded", "{}", run.ledger_text());
    let paths = workspaces(&lab);
    assert_eq!(paths.len(), 2);
    assert_eq!(paths[0], paths[1]);
    assert!(
        paths
            .iter()
            .all(|path| path != &workspace && !path.exists())
    );
    assert_eq!(
        std::fs::read_to_string(workspace.join("draft.txt")).unwrap(),
        "attempt 2"
    );
    assert!(!workspace.join("delete.txt").exists());
}

#[test]
fn keeping_a_run_keeps_the_live_retry_workspace() {
    let (run, lab, workspace) = folder_run_with_keep(false, true, true);
    assert_eq!(run.settle().status, "succeeded", "{}", run.ledger_text());
    let paths = workspaces(&lab);
    assert_eq!(paths.len(), 2);
    assert_eq!(paths[0], paths[1]);
    assert_ne!(paths[0], workspace);
    assert_eq!(
        std::fs::read_to_string(paths[0].join("draft.txt")).unwrap(),
        "attempt 2"
    );
    std::fs::write(paths[0].join("after-run.txt"), "still usable").unwrap();
    assert_eq!(
        std::fs::read_to_string(paths[0].join("after-run.txt")).unwrap(),
        "still usable"
    );
}

fn step(id: &str, title: &str, goal: &str) -> String {
    format!(
        "[[step]]\nid = \"{id}\"\nformation = \"solo\"\ntitle = \"{title}\"\n[step.brief]\ngoal = \"{goal}\"\n[[step.input]]\nid = \"port_in\"\nlabel = \"Input\"\n[[step.output]]\nid = \"port_out\"\nlabel = \"Result\"\n[[step.seat]]\nid = \"seat_{id}\"\nlabel = \"Seat\"\nagent = \"builder\"\nharness = \"openai-codex\"\nmodel = \"\"\neffort = \"medium\"\n\n"
    )
}

fn wire(id: &str, from: &str, to: &str) -> String {
    format!("[[wire]]\nid = \"{id}\"\nfrom = \"{from}\"\nto = \"{to}\"\n\n")
}

/// Input -> Work -> Review (pass Ship -> Done, fail back to Work), Review
/// judged by the chain Judge 1 -> Judge 2 when its kinds hold step,
/// with the given Limit cards.
fn pick_relay(kinds: &str, work_goal: &str, cards: &str) -> String {
    let mut relay = String::from(
        "schema = 7\nid = \"msn_pick\"\nslug = \"hello\"\ntitle = \"Pick\"\nrev = 1\n\n[[input_card]]\nid = \"inp_hello\"\ntitle = \"Hello\"\ngoal = \"Return the supplied input\"\n\n",
    );
    relay += &step("fmn_work", "Work", work_goal);
    relay += &step("fmn_ship", "Ship", "Ship it.");
    let judged = kinds.contains("judge");
    if judged {
        relay += &step("fmn_j1", "Judge 1", "Review the work.");
        relay += &step("fmn_j2", "Judge 2", "Decide.");
    }
    relay += &format!(
        "[[gate]]\nid = \"gate_review\"\ntitle = \"Review\"\nkinds = {kinds}\ncriterion = \"Judge the work\"\n\n[[end]]\nid = \"end_done\"\ntitle = \"Done\"\noutcome = \"done\"\n\n"
    );
    relay += &wire("edge_start", "inp_hello:out", "fmn_work:port_in");
    relay += &wire("edge_review", "fmn_work:port_out", "gate_review:in");
    relay += &wire("edge_pass", "gate_review:pass", "fmn_ship:port_in");
    relay += &wire("edge_fail", "gate_review:fail", "fmn_work:port_in");
    relay += &wire("edge_done", "fmn_ship:port_out", "end_done:in");
    if judged {
        relay += &wire("edge_judge", "gate_review:judge", "fmn_j1:port_in");
        relay += &wire("edge_chain", "fmn_j1:port_out", "fmn_j2:port_in");
        relay += &wire("edge_return", "fmn_j2:port_out", "gate_review:judge");
    }
    relay + cards
}

fn work_card(knobs: &str) -> String {
    format!("[[limit]]\nid = \"lim_cap\"\ntitle = \"Cap\"\nscope = \"fmn_work\"\n{knobs}\n")
}

fn verdict(verdict: &str, reason: &str) -> String {
    format!(
        "```ahjo-verdict\n{}\n```",
        json!({"verdict":verdict,"reason":reason,"evidence":[]})
    )
}

fn pick_block(attempt: i64, reason: &str, evidence: &[&str]) -> String {
    format!(
        "```ahjo-pick\n{}\n```",
        json!({"attempt":attempt,"reason":reason,"evidence":evidence})
    )
}

/// One executed attempt as the scripted lab saw it.
#[derive(Clone, Debug)]
struct Call {
    node: String,
    attempt: i64,
    input: String,
    picks: Vec<i64>,
    judge: bool,
}
impl Call {
    fn trail(&self) -> String {
        format!("{}#{}", self.node, self.attempt)
    }
}

type Responses = HashMap<&'static str, BTreeMap<i64, String>>;

/// The lab's events with scripted text: each node's nth call answers
/// `responses[node][n]`; a call with no script answers the lab's own text. A
/// node in `stall` keeps working until its Limit card is spent.
#[derive(Clone, Default)]
struct Scripted {
    calls: Arc<Mutex<Vec<Call>>>,
    responses: Arc<Mutex<Responses>>,
    stall: Option<(&'static str, i64)>,
}
impl Executor for Scripted {
    fn execute_step(
        &self,
        request: StepExecution,
        events: ExecutionSink,
    ) -> Result<StepResult, ahjo_relay_engine::Error> {
        (|| -> Result<StepResult, String> {
            let node = request.step.id.clone();
            let attempt = request.attempt;
            self.calls.lock().unwrap().push(Call {
                node: node.clone(),
                attempt,
                input: request.input_text.clone(),
                picks: request.pick_attempts.clone(),
                judge: request.judge,
            });
            if self
                .stall
                .is_some_and(|(stall, at)| stall == node && at == attempt)
            {
                while !request.limits.is_spent() {
                    std::thread::sleep(Duration::from_millis(10));
                }
                return Err("stopped at the limit".into());
            }
            let text = (self.responses.lock().unwrap().get(node.as_str()))
                .and_then(|script| script.get(&attempt).cloned());
            let mut result = LabExecutor
                .execute_step(request, events)
                .map_err(|error| error.message)?;
            if let Some(text) = text {
                result.text.clone_from(&text);
                for output in result.outputs.values_mut() {
                    output["text"] = text.clone().into();
                }
            }
            Ok(result)
        })()
        .map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
    }
}
impl Scripted {
    fn new(responses: Responses) -> Self {
        Self {
            responses: Arc::new(Mutex::new(responses)),
            ..Default::default()
        }
    }
    fn trail(&self) -> Vec<String> {
        self.calls.lock().unwrap().iter().map(Call::trail).collect()
    }
    fn calls_of(&self, node: &str) -> Vec<Call> {
        (self.calls.lock().unwrap().iter())
            .filter(|call| call.node == node)
            .cloned()
            .collect()
    }
}

fn script(entries: &[(&'static str, &[(i64, &str)])]) -> Responses {
    (entries.iter())
        .map(|(node, answers)| {
            let answers = (answers.iter())
                .map(|(attempt, text)| (*attempt, (*text).to_owned()))
                .collect();
            (*node, answers)
        })
        .collect()
}

/// Work's three drafts, each judged a fail; Judge 2's fourth answer is `pick`.
fn three_failed_drafts(pick: &str) -> Responses {
    let fails = [
        verdict("fail", "no tests"),
        verdict("fail", "retry untested"),
        verdict("fail", "tests break the build"),
    ];
    script(&[
        (
            "fmn_work",
            &[(1, "draft one"), (2, "draft two"), (3, "draft three")],
        ),
        (
            "fmn_j1",
            &[
                (1, "review one"),
                (2, "review two"),
                (3, "review three"),
                (4, "compared the three drafts"),
            ],
        ),
        (
            "fmn_j2",
            &[(1, &fails[0]), (2, &fails[1]), (3, &fails[2]), (4, pick)],
        ),
        ("fmn_ship", &[(1, "shipped")]),
    ])
}

struct Run {
    root: Scratch,
    c: Coordinator,
    id: String,
}
impl Run {
    fn start(relay: &str, executor: Scripted) -> Self {
        let root = Scratch::new();
        std::fs::write(root.0.join("relays/hello.relay.toml"), relay).unwrap();
        let c = Coordinator::open(&root.0, RunSettings::default(), Box::new(executor)).unwrap();
        // Nobody can put the user on a gate now, nor make a spent limit
        // wait (AH160); a run an older node started that way still runs to
        // its end.
        let start = if relay.contains("\"user\"") || relay.contains(STOP) {
            Coordinator::start_relay_as_old_node
        } else {
            Coordinator::start_relay
        };
        let id = start(
            &c,
            RunStart {
                relay: "hello".into(),
                input_card_id: "inp_hello".into(),
                expected_rev: 1,
                inputs: BTreeMap::from([("brief".into(), "the task".into())]),
                ..Default::default()
            },
        )
        .unwrap_or_else(|e| panic!("start: {e:?}"));
        Self { root, c, id }
    }
    /// Wait until the run is final, blocked, or waiting on a gate.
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
                self.ledger_text()
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    /// Resume once the worker that blocked the run has let go of it.
    fn resume(&self, request: ResumeRequest) -> Result<RunProjection, ahjo_relay_engine::Error> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match self.c.resume(&self.id, request.clone()) {
                Err(e) if e.code == "conflict" && e.message == "run is working" => {
                    assert!(Instant::now() < deadline, "the run's worker never stopped");
                    std::thread::sleep(Duration::from_millis(5));
                }
                result => return result,
            }
        }
    }
    fn events(&self) -> Vec<Value> {
        (self.ledger_text().lines())
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }
    fn of_type(&self, kind: &str) -> Vec<Value> {
        self.events()
            .into_iter()
            .filter(|e| e["type"] == kind)
            .collect()
    }
    fn ledger_text(&self) -> String {
        std::fs::read_to_string(self.root.0.join("runs").join(format!("{}.ndjson", self.id)))
            .unwrap()
    }
    fn pick_verdicts(&self) -> Vec<Value> {
        (self.of_type("gate_verdict").into_iter())
            .filter(|e| e["data"].get("pick").is_some())
            .collect()
    }
}

fn resume_with(grant: bool, pick_best: bool) -> ResumeRequest {
    ResumeRequest {
        grant,
        pick_best,
        actor: "agent:test".into(),
        ..Default::default()
    }
}

fn refused(result: Result<RunProjection, ahjo_relay_engine::Error>, words: &str) {
    match result {
        Err(e) if e.code == "invalid_input" && e.to_string().contains(words) => {}
        other => panic!("expected a refusal naming {words:?}, got {other:?}"),
    }
}

#[test]
fn a_step_limit_stops_at_its_rounds_and_a_grant_gives_one_more() {
    let lab = Scripted::new(three_failed_drafts(""));
    let run = Run::start(
        &pick_relay(
            "[\"judge\"]",
            "Draft.",
            &work_card(&format!("attempts = 2\n{STOP}")),
        ),
        lab.clone(),
    );
    let p = run.settle();
    assert_eq!(
        (
            p.status.as_str(),
            p.block_code.as_str(),
            p.resume_policy.as_str()
        ),
        ("blocked", "limit_reached", "grant_or_pick")
    );
    let block = run.of_type("run_blocked").pop().unwrap();
    assert_eq!(block["card_id"], "fmn_work");
    assert_eq!(
        block["data"]["limit"],
        json!({"kind":"attempts","limit_id":"lim_cap","card_id":"fmn_work","used":2,"max":2})
    );
    assert_eq!(block["data"]["reason"], "Work ran out of attempts (2)");
    let error = run.of_type("error").pop().unwrap();
    assert_eq!(
        (
            error["data"]["code"].as_str(),
            error["data"]["boundary"].as_str()
        ),
        (Some("limit_reached"), Some("limits"))
    );
    refused(
        run.resume(resume_with(false, false)),
        "resume it with --grant",
    );
    assert_eq!(
        run.resume(resume_with(true, false)).unwrap().status,
        "running"
    );
    let p = run.settle();
    assert_eq!(p.block_code, "limit_reached");
    let resumed = run.of_type("run_resumed").pop().unwrap();
    assert_eq!(
        resumed["data"]["grant"],
        json!({"limit_id":"lim_cap","kind":"attempts","amount":1})
    );
    let block = run.of_type("run_blocked").pop().unwrap();
    assert_eq!(block["data"]["limit"]["max"], 3);
    assert_eq!(block["data"]["limit"]["granted"], 1);
    assert_eq!(
        block["data"]["reason"],
        "Work ran out of attempts (3, 1 of them granted)"
    );
    assert_eq!(lab.calls_of("fmn_work").len(), 3);
}

#[test]
fn a_relay_limit_stops_the_whole_run_at_its_rounds() {
    let lab = Scripted::new(three_failed_drafts(""));
    let card = "[[limit]]\nid = \"lim_all\"\ntitle = \"All\"\nscope = \"inp_hello\"\nattempts = 4\nwhen_spent = \"stop\"\n";
    let run = Run::start(&pick_relay("[\"judge\"]", "Draft.", card), lab.clone());
    let p = run.settle();
    assert_eq!(
        (p.block_code.as_str(), p.resume_policy.as_str()),
        ("limit_reached", "grant")
    );
    assert_eq!(
        lab.trail(),
        ["fmn_work#1", "fmn_j1#1", "fmn_j2#1", "fmn_work#2"]
    );
    let block = run.of_type("run_blocked").pop().unwrap();
    assert_eq!(block["card_id"], "fmn_j1");
    assert_eq!(block["data"]["reason"], "The relay ran out of attempts (4)");
    // A relay card never picks.
    refused(run.resume(resume_with(false, true)), "nothing to pick");
}

#[test]
fn a_grant_resumes_only_a_spent_limit() {
    let mut responses = three_failed_drafts("");
    responses
        .get_mut("fmn_j2")
        .unwrap()
        .insert(1, "```ahjo-verdict\n{invalid}\n```".into());
    let run = Run::start(
        &pick_relay("[\"judge\"]", "Draft.", &work_card("attempts = 3")),
        Scripted::new(responses),
    );
    let p = run.settle();
    assert_eq!(p.block_code, "invalid_judge_result");
    refused(run.resume(resume_with(true, false)), "nothing to grant");
    refused(run.resume(resume_with(false, true)), "nothing to pick");
}

#[test]
fn a_fail_limit_keeps_the_judged_attempts_without_blocking() {
    let lab = Scripted::new(three_failed_drafts(""));
    let run = Run::start(
        &pick_relay(
            "[\"judge\"]",
            "Draft.",
            &work_card("attempts = 2\nwhen_spent = \"fail\""),
        ),
        lab.clone(),
    );
    let p = run.settle();
    assert!(p.r#final);
    assert_eq!(p.status, "failed");
    let failed = run.of_type("run_failed").pop().unwrap();
    assert_eq!(failed["actor"], "archond");
    assert_eq!(failed["data"]["code"], "limit_reached");
    assert_eq!(failed["data"]["limit"]["used"], 2);
    assert!(
        run.of_type("run_blocked").is_empty() && run.of_type("error").is_empty(),
        "{}",
        run.ledger_text()
    );
    let outputs = run
        .of_type("card_output")
        .into_iter()
        .filter(|e| e["card_id"] == "fmn_work")
        .count();
    assert_eq!(outputs, 2, "the attempts stay as evidence");
}

#[test]
fn a_fail_token_limit_cuts_off_the_working_attempt() {
    let run = Run::start(
        &pick_relay(
            "[\"judge\"]",
            "Draft. archon-lab-tokens: 150",
            &work_card("tokens = 100\nwhen_spent = \"fail\""),
        ),
        Scripted::default(),
    );
    let p = run.settle();
    assert_eq!(p.status, "failed");
    let failed = run.of_type("run_failed").pop().unwrap();
    assert_eq!(
        failed["data"]["limit"],
        json!({"kind":"tokens","limit_id":"lim_cap","card_id":"fmn_work","used":150,"max":100})
    );
    assert_eq!(
        failed["data"]["reason"],
        "Work ran out of tokens (150 of 100)"
    );
    let usage = run.of_type("token_usage");
    assert_eq!(
        (usage.len(), usage[0]["data"]["tokens"].as_i64()),
        (1, Some(150))
    );
    assert!(
        run.of_type("card_output")
            .iter()
            .all(|e| e["card_id"] != "fmn_work")
    );
}

#[test]
fn a_fail_time_limit_warns_then_cuts_off_the_working_attempt() {
    let run = Run::start(
        &pick_relay(
            "[\"judge\"]",
            "Draft. archon-lab-issue: 6s",
            &work_card("seconds = 2\nwarn_seconds = 1\nwhen_spent = \"fail\""),
        ),
        Scripted::default(),
    );
    let p = run.settle();
    assert_eq!(p.status, "failed");
    let failed = run.of_type("run_failed").pop().unwrap();
    assert_eq!(failed["data"]["limit"]["kind"], "time");
    assert_eq!(failed["data"]["reason"], "Work ran out of time (2 s)");
    let warnings = run.of_type("limit_warning");
    assert_eq!(warnings.len(), 1, "{}", run.ledger_text());
    assert_eq!(warnings[0]["seat_id"], "seat_fmn_work");
    assert!(warnings[0]["data"]["text"].as_str().unwrap().starts_with("Ahjo: 1 s left of this step's working time (Limit card Cap). When it runs out the step stops and the run fails"));
}

#[test]
fn a_best_card_picks_the_best_judged_attempt_and_goes_on() {
    let lab = Scripted::new(three_failed_drafts(&pick_block(
        2,
        "the only draft whose tests pass",
        &["draft two: retry covered"],
    )));
    let run = Run::start(
        &pick_relay(
            "[\"judge\"]",
            "Draft.",
            &work_card("attempts = 3\nwhen_spent = \"best\""),
        ),
        lab.clone(),
    );
    let p = run.settle();
    assert_eq!(
        (p.status.as_str(), p.r#final),
        ("picked", true),
        "{}",
        run.ledger_text()
    );
    assert_eq!(
        lab.trail(),
        [
            "fmn_work#1",
            "fmn_j1#1",
            "fmn_j2#1",
            "fmn_work#2",
            "fmn_j1#2",
            "fmn_j2#2",
            "fmn_work#3",
            "fmn_j1#3",
            "fmn_j2#3",
            "fmn_j1#4",
            "fmn_j2#4",
            "fmn_ship#1"
        ]
    );
    assert!(run.of_type("run_blocked").is_empty() && run.of_type("error").is_empty());
    // Both judges compare every judged attempt side by side; the last reads
    // the first's recommendation below the attempts.
    let (j1, j2) = (
        lab.calls_of("fmn_j1")[3].clone(),
        lab.calls_of("fmn_j2")[3].clone(),
    );
    for call in [&j1, &j2] {
        for text in [
            "Pick the best attempt of Work",
            "criterion: Judge the work",
            "attempt 1\nverdict: fail\nreason: no tests",
            "draft one",
            "attempt 2\nverdict: fail\nreason: retry untested",
            "draft two",
            "attempt 3",
            "draft three",
        ] {
            assert!(
                call.input.contains(text),
                "{}'s pick input lacks {text:?}:\n{}",
                call.node,
                call.input
            );
        }
        assert_eq!(call.picks, [1, 2, 3]);
        assert_eq!(call.judge, call.node == "fmn_j2");
    }
    assert!(!j1.input.contains("recommendation from"));
    assert_eq!(
        j2.input,
        format!(
            "{}\nrecommendation from Judge 1:\ncompared the three drafts\n",
            j1.input
        )
    );
    let started = run.of_type("pick_started");
    assert_eq!(started.len(), 1);
    let started = &started[0];
    assert_eq!(
        (started["card_id"].as_str(), started["gate_id"].as_str()),
        (Some("fmn_work"), Some("gate_review"))
    );
    assert_eq!(started["data"]["trigger"], "when_spent");
    assert_eq!(started["data"]["judge_chain"], json!(["fmn_j1", "fmn_j2"]));
    assert_eq!(
        started["data"]["limit"],
        json!({"kind":"attempts","limit_id":"lim_cap","card_id":"fmn_work","used":3,"max":3})
    );
    assert_eq!(started["data"]["candidates"].as_array().unwrap().len(), 3);
    let verdicts = run.pick_verdicts();
    assert_eq!(verdicts.len(), 1);
    let (verdict, pick) = (&verdicts[0]["data"], &verdicts[0]["data"]["pick"]);
    assert_eq!(
        (verdict["verdict"].as_str(), verdict["route_port"].as_str()),
        (Some("pass"), Some("pass"))
    );
    assert_eq!(verdict["reason"], "the only draft whose tests pass");
    assert_eq!(
        verdict["evidence"],
        json!([{"kind":"judge","text":"draft two: retry covered"}])
    );
    assert_eq!(
        (pick["attempt"].as_i64(), pick["decided_by"].as_str()),
        (Some(2), Some("fmn_j2"))
    );
    assert_eq!(pick["candidates"], json!([1, 2, 3]));
    assert_eq!(pick["pick_seq"], started["seq"]);
    // Ship runs on the picked draft, with nothing marking it as picked.
    let ship = &lab.calls_of("fmn_ship")[0];
    assert_eq!(ship.input, "draft two");
    let picked = run.of_type("run_picked").pop().unwrap();
    assert_eq!(picked["data"]["picks"][0]["attempt"], 2);
    // The attempts evidence joins each judge's verdict to the draft it
    // judged and marks the draft the judge picked (#219).
    let attempts = run.c.attempts(&run.id, None).unwrap();
    let work = &attempts.steps[0];
    assert_eq!(work.step_id, "fmn_work");
    let judged: Vec<_> = (work.attempts.iter())
        .map(|a| {
            let v = &a.verdicts[0];
            (
                a.attempt,
                a.outputs[0].text.text.as_str(),
                v.verdict.as_str(),
                v.reason.text.as_str(),
            )
        })
        .collect();
    assert_eq!(
        judged,
        [
            (1, "draft one", "fail", "no tests"),
            (2, "draft two", "fail", "retry untested"),
            (3, "draft three", "fail", "tests break the build"),
        ]
    );
    let pick = work.attempts[1].picked.as_ref().expect("draft two picked");
    assert_eq!(
        (pick.decided_by.as_str(), pick.reason.text.as_str()),
        ("fmn_j2", "the only draft whose tests pass")
    );
    assert_eq!(
        (pick.candidates.as_slice(), pick.trigger.as_str()),
        (&[1, 2, 3][..], "when_spent")
    );
    assert!(work.attempts[0].picked.is_none() && work.attempts[2].picked.is_none());
    let judge = (attempts.steps.iter())
        .find(|s| s.step_id == "fmn_j1")
        .unwrap();
    assert_eq!(
        (judge.judge_of.as_slice(), judge.attempts.len()),
        (&["gate_review".to_string()][..], 4)
    );
    let only = run.c.attempts(&run.id, Some("fmn_ship")).unwrap();
    assert_eq!(only.steps.len(), 1);
    assert_eq!(only.steps[0].attempts[0].status, "done");
    let missing = run.c.attempts(&run.id, Some("fmn_nowhere")).unwrap_err();
    assert_eq!(missing.code, "not_found");
}

/// A waiting user gate quotes the output that feeds it, and the attempts
/// show each verdict the user gave (#219).
#[test]
fn a_user_gate_quotes_its_input_and_the_attempts_keep_each_answer() {
    let lab = Scripted::new(three_failed_drafts(""));
    let run = Run::start(
        &pick_relay(
            "[\"user\"]",
            "Draft.",
            &work_card("attempts = 2\nwhen_spent = \"best\""),
        ),
        lab,
    );
    for (n, draft) in [(1, "draft one"), (2, "draft two")] {
        let p = run.settle();
        let seq = p.waiting_gates[0].requested_seq;
        let request = run.c.gate_request(&run.id, "gate_review").unwrap();
        assert_eq!(
            (request.requested_seq, request.criterion.as_str()),
            (seq, "Judge the work")
        );
        assert_eq!(
            (
                request.input.from_card_id.as_str(),
                request.input.from_port_id.as_str(),
                request.input.text.as_str(),
                request.input.truncated
            ),
            ("fmn_work", "port_out", draft, false)
        );
        let details = run.c.gate_driver_request(&run.id, "gate_review").unwrap();
        let fail = &details.routes[1];
        let target = &fail.targets[0];
        assert_eq!(target.card_id, "fmn_work");
        let Some(ahjo_relay_model::DecisionTargetKind::Step { limits, .. }) = &target.detail else {
            panic!("expected a step target")
        };
        assert_eq!(limits[0].used as usize, n);
        assert_eq!(limits[0].max, 2);
        assert_eq!(limits[0].left as usize, 2 - n);
        if n == 2 {
            assert!(fail.picks_best);
        }
        let work = &run.c.attempts(&run.id, Some("fmn_work")).unwrap().steps[0];
        let asked = &work.attempts[n - 1].verdicts[0];
        assert!(asked.pending && asked.verdict.is_empty(), "{asked:?}");
        run.c
            .record_verdict(
                &run.id,
                "gate_review",
                UserVerdict {
                    requested_seq: seq,
                    verdict: "fail".into(),
                    reason: format!("not yet {n}"),
                    actor: "user".into(),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    let p = run.settle();
    let request = run.c.gate_request(&run.id, "gate_review").unwrap();
    assert!(request.pick.is_some(), "the pick request is served");
    let details = run.c.gate_driver_request(&run.id, "gate_review").unwrap();
    assert!(details.picks_best);
    assert_eq!(details.routes.len(), 1);
    run.c
        .record_pick(
            &run.id,
            "gate_review",
            UserPick {
                requested_seq: p.waiting_gates[0].requested_seq,
                attempt: 1,
                reason: "the first reads better".into(),
                actor: "user".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(run.settle().status, "picked", "{}", run.ledger_text());
    assert!(matches!(
        run.c.gate_request(&run.id, "gate_review"),
        Err(error) if error.code == "not_pending"
    ));
    assert!(matches!(
        run.c.gate_request(&run.id, "gate_nowhere"),
        Err(error) if error.code == "not_found"
    ));
    let work = &run.c.attempts(&run.id, Some("fmn_work")).unwrap().steps[0];
    let answers: Vec<_> = (work.attempts.iter())
        .map(|a| {
            let v = &a.verdicts[0];
            (
                v.verdict.as_str(),
                v.reason.text.as_str(),
                v.decided_by.as_str(),
                v.pending,
            )
        })
        .collect();
    assert_eq!(
        answers,
        [
            ("fail", "not yet 1", "user", false),
            ("fail", "not yet 2", "user", false)
        ]
    );
    let pick = work.attempts[0].picked.as_ref().expect("the first picked");
    assert_eq!(pick.decided_by, "user");
}

#[test]
fn pick_best_resumes_a_spent_limit_block() {
    let mut responses = three_failed_drafts("");
    responses
        .get_mut("fmn_j1")
        .unwrap()
        .insert(3, "compared the two drafts".into());
    responses
        .get_mut("fmn_j2")
        .unwrap()
        .insert(3, pick_block(1, "smaller diff", &[]));
    let lab = Scripted::new(responses);
    let run = Run::start(
        &pick_relay(
            "[\"judge\"]",
            "Draft.",
            &work_card(&format!("attempts = 2\n{STOP}")),
        ),
        lab.clone(),
    );
    let p = run.settle();
    assert_eq!(
        (p.status.as_str(), p.resume_policy.as_str()),
        ("blocked", "grant_or_pick")
    );
    refused(
        run.resume(resume_with(false, false)),
        "--pick-best to take the best attempt",
    );
    refused(run.resume(resume_with(true, true)), "not both");
    run.resume(resume_with(false, true)).unwrap();
    let p = run.settle();
    assert_eq!(p.status, "picked", "{}", run.ledger_text());
    assert_eq!(
        lab.trail(),
        [
            "fmn_work#1",
            "fmn_j1#1",
            "fmn_j2#1",
            "fmn_work#2",
            "fmn_j1#2",
            "fmn_j2#2",
            "fmn_j1#3",
            "fmn_j2#3",
            "fmn_ship#1"
        ]
    );
    assert_eq!(lab.calls_of("fmn_ship")[0].input, "draft one");
    assert_eq!(run.of_type("run_resumed")[0]["data"]["pick_best"], true);
    let pick = &run.pick_verdicts()[0]["data"]["pick"];
    assert_eq!(
        (pick["trigger"].as_str(), pick["attempt"].as_i64()),
        (Some("resume"), Some(1))
    );
    assert_eq!(pick["candidates"], json!([1, 2]));
}

#[test]
fn the_only_judged_attempt_is_taken_without_a_picker() {
    let lab = Scripted::new(three_failed_drafts(""));
    let run = Run::start(
        &pick_relay(
            "[\"judge\"]",
            "Draft.",
            &work_card("attempts = 1\nwhen_spent = \"best\""),
        ),
        lab.clone(),
    );
    assert_eq!(run.settle().status, "picked", "{}", run.ledger_text());
    assert_eq!(
        lab.trail(),
        ["fmn_work#1", "fmn_j1#1", "fmn_j2#1", "fmn_ship#1"]
    );
    let verdict = &run.pick_verdicts()[0]["data"];
    assert_eq!(verdict["reason"], "the only attempt Review judged");
    assert_eq!(verdict["pick"]["decided_by"], "ahjo");
}

#[test]
fn an_attempt_the_limit_cut_is_never_a_candidate() {
    let mut responses = three_failed_drafts("");
    responses
        .get_mut("fmn_j1")
        .unwrap()
        .insert(3, "compared the two drafts".into());
    responses
        .get_mut("fmn_j2")
        .unwrap()
        .insert(3, pick_block(2, "covers retry", &[]));
    let lab = Scripted {
        stall: Some(("fmn_work", 3)),
        ..Scripted::new(responses)
    };
    let run = Run::start(
        &pick_relay(
            "[\"judge\"]",
            "Draft.",
            &work_card("seconds = 2\nwhen_spent = \"best\""),
        ),
        lab.clone(),
    );
    assert_eq!(run.settle().status, "picked", "{}", run.ledger_text());
    assert_eq!(lab.calls_of("fmn_j2")[2].picks, [1, 2]);
    assert_eq!(lab.calls_of("fmn_ship")[0].input, "draft two");
    let error = run.of_type("error").pop().unwrap();
    assert_eq!(
        (
            error["card_id"].as_str(),
            error["data"]["limit"]["kind"].as_str()
        ),
        (Some("fmn_work"), Some("time"))
    );
    let started = &run.of_type("pick_started")[0];
    assert_eq!(started["data"]["limit"]["kind"], "time");
}

#[test]
fn a_user_picks_at_a_user_gate() {
    let lab = Scripted::new(three_failed_drafts(""));
    let run = Run::start(
        &pick_relay(
            "[\"user\"]",
            "Draft.",
            &work_card("attempts = 2\nwhen_spent = \"best\""),
        ),
        lab.clone(),
    );
    for _ in 0..2 {
        let p = run.settle();
        let gate = &p.waiting_gates[0];
        assert!(gate.pick.is_none(), "a verdict request is no pick");
        run.c
            .record_verdict(
                &run.id,
                "gate_review",
                UserVerdict {
                    requested_seq: gate.requested_seq,
                    verdict: "fail".into(),
                    reason: "not yet".into(),
                    ..Default::default()
                },
            )
            .unwrap();
    }
    let p = run.settle();
    let request = run.of_type("user_input_requested").pop().unwrap();
    assert_eq!(request["data"]["pick"]["candidates"], json!([1, 2]));
    let seq = p.waiting_gates[0].requested_seq;
    assert_eq!(
        p.waiting_gates[0]
            .pick
            .as_ref()
            .map(|pick| &pick["candidates"]),
        Some(&json!([1, 2])),
        "the waiting gate says it waits for a pick"
    );
    refused(
        run.c.record_verdict(
            &run.id,
            "gate_review",
            UserVerdict {
                requested_seq: seq,
                verdict: "pass".into(),
                ..Default::default()
            },
        ),
        "answer it with ahjo run pick",
    );
    refused(
        run.c.record_pick(
            &run.id,
            "gate_review",
            UserPick {
                requested_seq: seq,
                attempt: 3,
                ..Default::default()
            },
        ),
        "pick one of 1 or 2",
    );
    run.c
        .record_pick(
            &run.id,
            "gate_review",
            UserPick {
                requested_seq: seq,
                attempt: 1,
                reason: "the first reads better".into(),
                actor: "user".into(),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(run.settle().status, "picked", "{}", run.ledger_text());
    let verdict = &run.pick_verdicts()[0];
    assert_eq!(verdict["data"]["requested_seq"].as_u64(), Some(seq));
    assert_eq!(verdict["data"]["pick"]["decided_by"], "user");
    assert_eq!(verdict["data"]["reason"], "the first reads better");
    assert_eq!(lab.calls_of("fmn_ship")[0].input, "draft one");
}

#[test]
fn a_malformed_judge_pick_blocks_and_a_resume_asks_again() {
    let mut responses = three_failed_drafts("I like the second one");
    responses
        .get_mut("fmn_j2")
        .unwrap()
        .insert(5, pick_block(3, "the last is complete", &[]));
    let lab = Scripted::new(responses);
    let run = Run::start(
        &pick_relay(
            "[\"judge\"]",
            "Draft.",
            &work_card("attempts = 3\nwhen_spent = \"best\""),
        ),
        lab.clone(),
    );
    let p = run.settle();
    assert_eq!(
        (p.status.as_str(), p.block_code.as_str()),
        ("blocked", "invalid_judge_pick"),
        "{}",
        run.ledger_text()
    );
    let failed = run.of_type("judge_attempt_failed").pop().unwrap();
    assert_eq!(failed["data"]["code"], "invalid_judge_pick");
    run.resume(resume_with(false, false)).unwrap();
    assert_eq!(run.settle().status, "picked", "{}", run.ledger_text());
    // Judge 1's recommendation is kept; only the final judge is asked again.
    assert_eq!(lab.calls_of("fmn_j1").len(), 4);
    assert_eq!(lab.calls_of("fmn_j2").len(), 5);
    assert_eq!(lab.calls_of("fmn_ship")[0].input, "draft three");
}

#[test]
fn a_resume_field_the_node_does_not_know_is_refused() {
    let known: Result<ResumeRequest, _> = serde_json::from_str(
        r#"{"grant":true,"pick_best":false,"reason":"one more","actor":"user","mode":"reattach","take_fail":false}"#,
    );
    assert!(known.is_ok());
    let unknown: Result<ResumeRequest, _> =
        serde_json::from_str(r#"{"grant":true,"completed_dispatch_id":"x"}"#);
    assert!(
        unknown
            .unwrap_err()
            .to_string()
            .contains("unknown field `completed_dispatch_id`")
    );
}

/// Work's first attempt on a node that goes down while its seat works: the
/// attempt records its dispatch, and the test cuts the ledger back to it as a
/// crash leaves it. Reattached after the restart, the seat has spent `tokens`
/// and works on until its Limit card is spent.
#[derive(Clone, Default)]
struct Lost {
    tokens: i64,
    cut_after: Arc<Mutex<Option<Duration>>>,
}
impl Executor for Lost {
    fn execute_step(
        &self,
        request: StepExecution,
        events: ExecutionSink,
    ) -> Result<StepResult, ahjo_relay_engine::Error> {
        (|| -> Result<StepResult, String> {
            if request.step.id != "fmn_work" || request.attempt != 1 {
                return LabExecutor
                    .execute_step(request, events)
                    .map_err(|error| error.message);
            }
            let seat = request.step.seats[0].id.clone();
            events
                .emit(ExecutionEvent {
                    kind: "seat_dispatch".into(),
                    seat_id: seat.clone(),
                    data: json!({"dispatch_id":"dsp_lost","card_id":"fmn_work","seat_id":seat})
                        .as_object()
                        .unwrap()
                        .clone(),
                })
                .map_err(|error| error.message)?;
            Err("the node went down".into())
        })()
        .map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
    }
    fn reattach(&self, dispatch: OpenDispatch) -> Result<StepResult, ahjo_relay_engine::Error> {
        (|| -> Result<StepResult, String> {
            let began = Instant::now();
            if self.tokens > 0 {
                dispatch
                    .limits
                    .count_tokens(&dispatch.dispatch_id, self.tokens);
            }
            while !dispatch.limits.is_spent() {
                if began.elapsed() > Duration::from_secs(15) {
                    return Err("the Limit card never cut the seat off".into());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            *self.cut_after.lock().unwrap() = Some(began.elapsed());
            Err("stopped at the limit".into())
        })()
        .map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
    }
}

/// What a limit said before AH160 to wait for a grant when it is spent: a
/// run an older node started may still carry it.
const STOP: &str = "when_spent = \"stop\"";

/// Start the relay, cut its ledger back to Work's open dispatch with the
/// attempt begun `worked` before it, and restart the node on that ledger.
fn restarted_at_dispatch(relay: &str, lost: Lost, worked: Duration) -> Run {
    let root = Scratch::new();
    std::fs::write(root.0.join("relays/hello.relay.toml"), relay).unwrap();
    let c = Coordinator::open(&root.0, RunSettings::default(), Box::new(lost.clone())).unwrap();
    let start = if relay.contains(STOP) {
        Coordinator::start_relay_as_old_node
    } else {
        Coordinator::start_relay
    };
    let id = start(
        &c,
        RunStart {
            relay: "hello".into(),
            input_card_id: "inp_hello".into(),
            expected_rev: 1,
            inputs: BTreeMap::from([("brief".into(), "the task".into())]),
            ..Default::default()
        },
    )
    .unwrap();
    let run = Run { root, c, id };
    assert_eq!(run.settle().status, "blocked", "{}", run.ledger_text());
    let Run { root, c, id } = run;
    drop(c);
    let path = root.0.join("runs").join(format!("{id}.ndjson"));
    let text = std::fs::read_to_string(&path).unwrap();
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let event = |line: &str| serde_json::from_str::<Value>(line).unwrap();
    let dispatch = (lines.iter())
        .position(|line| event(line)["type"] == "seat_dispatch")
        .unwrap();
    lines.truncate(dispatch + 1);
    let started = (lines.iter())
        .rposition(|line| {
            event(line)["type"] == "card_started" && event(line)["card_id"] == "fmn_work"
        })
        .unwrap();
    let ts = event(&lines[started])["ts"].as_str().unwrap().to_owned();
    let rfc3339 = &::time::format_description::well_known::Rfc3339;
    let earlier = ::time::OffsetDateTime::parse(&ts, rfc3339).unwrap() - worked;
    lines[started] = lines[started].replace(&ts, &earlier.format(rfc3339).unwrap());
    std::fs::write(&path, lines.join("\n") + "\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let c = loop {
        match Coordinator::open(&root.0, RunSettings::default(), Box::new(lost.clone())) {
            Ok(c) => break c,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => panic!("restart: {e}"),
        }
    };
    Run { root, c, id }
}

impl Run {
    fn abandoned(&self, dispatch: &str) -> bool {
        (self.of_type("seat_result").iter())
            .any(|e| e["data"]["dispatch_id"] == dispatch && e["data"]["status"] == "abandoned")
    }
}

#[test]
fn a_seat_reattached_after_a_restart_is_cut_off_by_the_time_it_worked_before() {
    let lost = Lost::default();
    let run = restarted_at_dispatch(
        &pick_relay(
            "[\"judge\"]",
            "Draft.",
            &work_card("seconds = 5\nwhen_spent = \"fail\""),
        ),
        lost.clone(),
        Duration::from_secs(10),
    );
    let p = run.settle();
    assert_eq!(p.status, "failed", "{}", run.ledger_text());
    let resumed = run.of_type("run_resumed").pop().unwrap();
    assert_eq!(resumed["actor"], "ahjo:restart");
    let cut = lost
        .cut_after
        .lock()
        .unwrap()
        .expect("the seat was reattached");
    assert!(
        cut < Duration::from_secs(3),
        "the reattached seat got its card's whole time again: cut off after {cut:?}"
    );
    let failed = run.of_type("run_failed").pop().unwrap();
    assert_eq!(failed["data"]["limit"]["kind"], "time");
    assert_eq!(failed["data"]["reason"], "Work ran out of time (5 s)");
    assert!(run.abandoned("dsp_lost"), "{}", run.ledger_text());
    assert!(
        run.of_type("card_output")
            .iter()
            .all(|e| e["card_id"] != "fmn_work")
    );
}

#[test]
fn a_seat_reattached_after_a_restart_is_cut_off_at_its_tokens() {
    let run = restarted_at_dispatch(
        &pick_relay(
            "[\"judge\"]",
            "Draft.",
            &work_card(&format!("tokens = 100\n{STOP}")),
        ),
        Lost {
            tokens: 150,
            ..Default::default()
        },
        Duration::ZERO,
    );
    let p = run.settle();
    assert_eq!(
        (p.status.as_str(), p.block_code.as_str()),
        ("blocked", "limit_reached"),
        "{}",
        run.ledger_text()
    );
    let usage = run.of_type("token_usage");
    assert_eq!(usage.len(), 1, "{}", run.ledger_text());
    assert_eq!(
        (
            usage[0]["data"]["dispatch_id"].as_str(),
            usage[0]["data"]["tokens"].as_i64()
        ),
        (Some("dsp_lost"), Some(150))
    );
    let error = (run.of_type("error").into_iter())
        .find(|e| e["data"]["code"] == "limit_reached")
        .unwrap();
    assert_eq!(
        error["data"]["limit"],
        json!({"kind":"tokens","limit_id":"lim_cap","card_id":"fmn_work","used":150,"max":100})
    );
    assert!(run.abandoned("dsp_lost"), "{}", run.ledger_text());
}

/// Nobody waits for a person (AH160): a limit that does not say what
/// happens fails the run when it is spent, and the reason names the cap.
#[test]
fn an_unset_limit_fails_the_run_and_names_its_cap() {
    let lab = Scripted::new(three_failed_drafts(""));
    let run = Run::start(
        &pick_relay("[\"judge\"]", "Draft.", &work_card("attempts = 2")),
        lab.clone(),
    );
    let p = run.settle();
    assert_eq!(p.status, "failed", "{}", run.ledger_text());
    assert!(
        run.of_type("run_blocked").is_empty(),
        "{}",
        run.ledger_text()
    );
    let failed = run.of_type("run_failed").pop().unwrap();
    assert_eq!(failed["data"]["code"], "limit_reached");
    assert_eq!(failed["data"]["reason"], "Work ran out of attempts (2)");
}

/// "The best goes on" when the gate judged an attempt; with none to pick,
/// the run fails naming the cap rather than wait for a person (AH160).
#[test]
fn a_best_limit_with_no_judged_attempt_fails_the_run_and_names_its_cap() {
    let run = restarted_at_dispatch(
        &pick_relay(
            "[\"judge\"]",
            "Draft.",
            &work_card("tokens = 100\nwhen_spent = \"best\""),
        ),
        Lost {
            tokens: 150,
            ..Default::default()
        },
        Duration::ZERO,
    );
    let p = run.settle();
    assert_eq!(p.status, "failed", "{}", run.ledger_text());
    assert!(
        run.of_type("pick_started").is_empty(),
        "{}",
        run.ledger_text()
    );
    let failed = run.of_type("run_failed").pop().unwrap();
    assert_eq!(failed["data"]["code"], "limit_reached");
    assert_eq!(failed["data"]["limit"]["kind"], "tokens");
    assert!(
        failed["data"]["reason"]
            .as_str()
            .unwrap()
            .contains("tokens"),
        "{failed}"
    );
}
