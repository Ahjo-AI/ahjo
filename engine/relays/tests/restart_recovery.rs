//! A node that stops and starts again, as an upgrade does, takes up the runs
//! it stopped by itself: their seats kept working in their sessions, so the
//! run reattaches to them without sending the work again (ahjo-y33). A block
//! the restart did not cause still waits for a person.
#[allow(dead_code)]
mod run_support;

use ahjo_relay_engine::{
    Coordinator, ExecutionEvent, ExecutionSink, Executor, LeftSeat, OpenDispatch, RunEvent,
    RunSettings, StepExecution, StepResult,
};
use ahjo_relay_model::{ResumeRequest, RunStart};
use run_support::Scratch;
use serde_json::json;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

/// What the seat's agent does in its session, which outlives the node.
#[derive(Default)]
struct Agent {
    /// The agent has finished its turn and said so.
    finished: AtomicBool,
    /// The seat's session ended while the node was down.
    gone: AtomicBool,
    /// The agent finishes its turn just as the node begins to stop.
    finishes_at_shutdown: AtomicBool,
    /// How many times the step's work was sent to a seat.
    dispatched: AtomicUsize,
    /// Ending the seat for an abort takes until the node stops.
    slow_to_end: AtomicBool,
    /// The seat has seen the abort.
    aborting: AtomicBool,
    /// Whether the last reattach may ask a seat that stopped short to go on.
    may_ask_to_go_on: Mutex<Option<bool>>,
    /// The seat holds on through the node's grace until the node cancels it.
    holds_through_grace: AtomicBool,
    /// Asked when the node cancels the held seat after its grace: the abort a
    /// person gives in that moment.
    abort_after_grace: Mutex<Option<AbortAfterGrace>>,
    /// The abort given after the grace, for the test to see how it ended.
    abort_given: Mutex<Option<std::thread::JoinHandle<Aborted>>>,
}

type Aborted = Result<ahjo_relay_model::RunProjection, ahjo_relay_engine::Error>;
/// Gives the abort and returns once it has answered or is recorded.
type AbortAfterGrace = Box<dyn FnOnce() -> std::thread::JoinHandle<Aborted> + Send>;

/// A seat executor that behaves as the real one does across a restart: on
/// shutdown it detaches from the seat and leaves it working.
#[derive(Clone)]
struct Seat(Arc<Agent>);

fn result(step: &ahjo_relay_model::Step) -> StepResult {
    StepResult {
        status: "done".into(),
        text: "built".into(),
        outputs: step
            .outputs
            .iter()
            .map(|port| (port.id.clone(), json!({"text":"built"})))
            .collect(),
    }
}

fn emit(
    sink: &ExecutionSink,
    kind: &str,
    seat: &str,
    data: serde_json::Value,
) -> Result<(), String> {
    sink.emit(ExecutionEvent {
        kind: kind.into(),
        seat_id: seat.into(),
        data: data.as_object().unwrap().clone(),
    })
    .map_err(|error| error.message)
}

impl Executor for Seat {
    fn execute_step(
        &self,
        request: StepExecution,
        sink: ExecutionSink,
    ) -> Result<StepResult, ahjo_relay_engine::Error> {
        (|| -> Result<StepResult, String> {
            let seat = &request.step.seats[0].id;
            let dispatch = format!("dsp_{}_{}_{}", request.run_id, seat, request.attempt);
            emit(&sink, "seat_dispatch", seat, json!({"dispatch_id":dispatch,"step_id":request.step.id,"seat_id":seat}))?;
            self.0.dispatched.fetch_add(1, Ordering::SeqCst);
            // The agent works in its copy of the run folder from the start.
            std::fs::write(request.cwd.join("work"), "built").map_err(|error| error.to_string())?;
            loop {
                let stopping = request.stopping.load(Ordering::Acquire);
                if stopping && self.0.finishes_at_shutdown.load(Ordering::Acquire) {
                    self.0.finished.store(true, Ordering::Release);
                }
                if self.0.finished.load(Ordering::Acquire) {
                    emit(&sink, "seat_result", seat, json!({"dispatch_id":dispatch,"status":"ok","sentinel":{"run_id":request.run_id,"status":"ok"}}))?;
                    return Ok(result(&request.step));
                }
                let canceled = request.canceled.load(Ordering::Acquire);
                if stopping && self.0.holds_through_grace.load(Ordering::Acquire) {
                    if !canceled {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                    // The node gave up waiting; the person aborts now, and the
                    // seat lets go once the abort has answered or is recorded.
                    if let Some(abort) = self.0.abort_after_grace.lock().unwrap().take() {
                        *self.0.abort_given.lock().unwrap() = Some(abort());
                    }
                }
                if canceled && !stopping && self.0.slow_to_end.load(Ordering::Acquire) {
                    self.0.aborting.store(true, Ordering::Release);
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                if stopping || canceled {
                    if stopping {
                        emit(&sink, "seat_cleanup", seat, json!({"dispatch_id":dispatch,"outcome":"left_shutdown","cause":"shutdown"}))?;
                        return Err("coordinator shutdown".into());
                    }
                    return Err("canceled".into());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        })()
        .map_err(|message| ahjo_relay_engine::Error::new("executor_error", message))
    }
    fn reattach(&self, dispatch: OpenDispatch) -> Result<StepResult, ahjo_relay_engine::Error> {
        *self.0.may_ask_to_go_on.lock().unwrap() = Some(dispatch.may_ask_to_go_on);
        (|| -> Result<StepResult, String> {
            loop {
                if self.0.gone.load(Ordering::Acquire) {
                    return Err("seat_gone: the seat's session ended".into());
                }
                if self.0.finished.load(Ordering::Acquire) {
                    return Ok(result(&dispatch.step));
                }
                if dispatch
                    .stopping
                    .as_ref()
                    .is_some_and(|stopping| stopping.load(Ordering::Acquire))
                    || dispatch
                        .canceled
                        .as_ref()
                        .is_some_and(|canceled| canceled.load(Ordering::Acquire))
                {
                    return Err("coordinator shutdown".into());
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        })()
        .map_err(|message| ahjo_relay_engine::Error::new("executor_error", message))
    }
    fn recover_completed(&self, dispatch: OpenDispatch) -> Option<StepResult> {
        self.0
            .finished
            .load(Ordering::Acquire)
            .then(|| result(&dispatch.step))
    }
    fn end_left_seat(&self, _: LeftSeat) -> Result<String, ahjo_relay_engine::Error> {
        Ok("ended".into())
    }
}

struct Node {
    root: Scratch,
    folder: PathBuf,
    agent: Arc<Agent>,
}

impl Node {
    fn new() -> Self {
        let root = Scratch::new();
        // A run with --cwd on a folder outside any repository, as in the
        // dogfood run that found this.
        let folder = root.0.join("folder");
        std::fs::create_dir(&folder).unwrap();
        std::fs::write(folder.join("work"), "original").unwrap();
        Self {
            root,
            folder,
            agent: Arc::default(),
        }
    }

    /// Start the node; the previous one may still be letting go of its lock.
    /// Opening it decides and records any resume after the restart before it
    /// returns, so what it took up is in the ledger at once.
    fn start(&self) -> Coordinator {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match Coordinator::open(
                &self.root.0,
                RunSettings::default(),
                Box::new(Seat(self.agent.clone())),
            ) {
                Ok(c) => return c,
                Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => panic!("open: {e}"),
            }
        }
    }

    fn start_run(&self, c: &Coordinator) -> String {
        let id = c
            .start_relay(RunStart {
                relay: "hello".into(),
                input_card_id: "inp_hello".into(),
                expected_rev: 1,
                cwd: self.folder.to_string_lossy().into_owned(),
                inputs: BTreeMap::from([("brief".into(), "hello".into())]),
                ..Default::default()
            })
            .unwrap();
        self.until(&id, "the step's seat to be dispatched", |events| {
            events.iter().any(|e| e.kind == "seat_dispatch")
        });
        id
    }

    /// Stop the node as an upgrade does.
    fn stop(&self, c: Coordinator, id: &str) {
        c.shutdown(Instant::now() + Duration::from_secs(10))
            .unwrap();
        let run = c.run(id).unwrap();
        assert_eq!(run.status, "blocked", "{}", self.ledger_text(id));
        assert_eq!(run.block_code, "coordinator_shutdown");
        drop(c);
    }

    fn events(&self, id: &str) -> Vec<RunEvent> {
        ahjo_relay_engine::Ledger::new(self.root.0.join("runs").join(format!("{id}.ndjson")), id)
            .read()
            .unwrap()
    }

    fn ledger_text(&self, id: &str) -> String {
        std::fs::read_to_string(self.root.0.join("runs").join(format!("{id}.ndjson"))).unwrap()
    }

    fn until(&self, id: &str, what: &str, done: impl Fn(&[RunEvent]) -> bool) {
        let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
        while !done(&self.events(id)) {
            assert!(
                Instant::now() < deadline,
                "waited for {what}:\n{}",
                self.ledger_text(id)
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn settle(&self, c: &Coordinator, id: &str) -> ahjo_relay_model::RunProjection {
        let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
        loop {
            let run = c.run(id).unwrap();
            if run.r#final || run.status == "blocked" {
                return run;
            }
            assert!(
                Instant::now() < deadline,
                "run did not settle:\n{}",
                self.ledger_text(id)
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Waits until the user is told that the run needs them: a run reads as
    /// blocked a moment before its worker ends, and only then is it told.
    fn wait_until_told(&self, c: &Coordinator, id: &str) {
        let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
        while c.notifications(id).unwrap().is_empty() {
            assert!(
                Instant::now() < deadline,
                "the user is not told:\n{}",
                self.ledger_text(id)
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn restart_resumes(&self, id: &str) -> usize {
        self.events(id)
            .iter()
            .filter(|e| e.kind == "run_resumed" && e.actor == "ahjo:restart")
            .count()
    }

    fn dispatches(&self, id: &str) -> usize {
        self.events(id)
            .iter()
            .filter(|e| e.kind == "seat_dispatch")
            .count()
    }

    fn assert_built_once(&self, id: &str, run: &ahjo_relay_model::RunProjection) {
        assert_eq!(run.status, "succeeded", "{}", self.ledger_text(id));
        assert_eq!(
            self.agent.dispatched.load(Ordering::SeqCst),
            1,
            "the work was sent again"
        );
        assert_eq!(self.dispatches(id), 1);
        assert_eq!(
            std::fs::read_to_string(self.folder.join("work")).unwrap(),
            "built"
        );
    }
}

/// The user is not asked to act on a stop the restart already took up.
fn not_asked_to_act(c: &Coordinator, id: &str) {
    let asks: Vec<_> = c
        .notifications(id)
        .unwrap()
        .into_iter()
        .filter(|ask| ask["kind"] != "final")
        .collect();
    assert!(asks.is_empty(), "the user was asked: {asks:?}");
}

#[test]
fn a_seat_still_working_is_reattached_when_the_node_comes_back() {
    let node = Node::new();
    let c = node.start();
    let id = node.start_run(&c);
    node.stop(c, &id);

    let c = node.start();
    assert_eq!(node.restart_resumes(&id), 1, "{}", node.ledger_text(&id));
    assert_eq!(c.run(&id).unwrap().status, "running");
    // The seat is reattached on the coordinator's own thread, after start
    // returns: wait for it to be asked before reading what it was asked.
    let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
    let asked = loop {
        if let Some(asked) = *node.agent.may_ask_to_go_on.lock().unwrap() {
            break asked;
        }
        assert!(Instant::now() < deadline, "the seat was never reattached");
        std::thread::sleep(Duration::from_millis(5));
    };
    assert!(!asked, "a restart never asks a seat to go on");
    not_asked_to_act(&c, &id);
    node.agent.finished.store(true, Ordering::Release);
    let run = node.settle(&c, &id);
    node.assert_built_once(&id, &run);
    not_asked_to_act(&c, &id);
}

#[test]
fn a_seat_that_finished_while_the_node_was_down_is_kept_without_sending_it_again() {
    let node = Node::new();
    let c = node.start();
    let id = node.start_run(&c);
    node.stop(c, &id);
    node.agent.finished.store(true, Ordering::Release);

    let c = node.start();
    let run = node.settle(&c, &id);
    assert_eq!(node.restart_resumes(&id), 1);
    node.assert_built_once(&id, &run);
}

#[test]
fn a_seat_gone_while_the_node_was_down_waits_for_the_user() {
    let node = Node::new();
    let c = node.start();
    let id = node.start_run(&c);
    node.stop(c, &id);
    node.agent.gone.store(true, Ordering::Release);

    let c = node.start();
    let run = node.settle(&c, &id);
    assert_eq!(run.status, "blocked", "{}", node.ledger_text(&id));
    assert_eq!(run.block_code, "seat_gone");
    assert!(run.resume_allowed);
    assert_eq!(node.dispatches(&id), 1, "the work was sent again");
    node.wait_until_told(&c, &id);
    // The user's own resume may ask a seat to go on.
    c.resume(
        &id,
        ResumeRequest {
            actor: "user".into(),
            ..Default::default()
        },
    )
    .unwrap();
    node.settle(&c, &id);
    assert_eq!(*node.agent.may_ask_to_go_on.lock().unwrap(), Some(true));
}

#[test]
fn a_result_finished_as_the_node_stopped_is_published_once_after_it_starts() {
    let node = Node::new();
    node.agent
        .finishes_at_shutdown
        .store(true, Ordering::Release);
    let c = node.start();
    let id = node.start_run(&c);
    node.stop(c, &id);

    let c = node.start();
    let run = node.settle(&c, &id);
    assert_eq!(node.restart_resumes(&id), 1, "{}", node.ledger_text(&id));
    node.assert_built_once(&id, &run);
    assert_eq!(
        node.events(&id)
            .iter()
            .filter(|e| e.kind == "card_output" && e.card_id == "fmn_work")
            .count(),
        1
    );
}

#[test]
fn a_node_stopped_again_while_reattaching_reattaches_again() {
    let node = Node::new();
    let c = node.start();
    let id = node.start_run(&c);
    node.stop(c, &id);

    let c = node.start();
    assert_eq!(node.restart_resumes(&id), 1);
    node.stop(c, &id);

    let c = node.start();
    assert_eq!(node.restart_resumes(&id), 2, "{}", node.ledger_text(&id));
    node.agent.finished.store(true, Ordering::Release);
    let run = node.settle(&c, &id);
    node.assert_built_once(&id, &run);
    drop(c);

    // Starting once more after the run ended changes nothing.
    let before = node.ledger_text(&id);
    let c = node.start();
    assert_eq!(c.run(&id).unwrap().status, "succeeded");
    assert_eq!(node.ledger_text(&id), before);
}

#[test]
fn a_block_the_restart_did_not_cause_still_waits_for_the_user() {
    let node = Node::new();
    let c = node.start();
    let id = node.start_run(&c);
    node.stop(c, &id);
    // The user saw the run stop and the agent idle without its done line.
    ahjo_relay_engine::Ledger::new(node.root.0.join("runs").join(format!("{id}.ndjson")), &id)
        .append(RunEvent {
            kind: "run_resumed".into(),
            actor: "user".into(),
            timestamp: "2026-11-30T00:00:00Z".into(),
            data: json!({"resume_mode":"reattach"})
                .as_object()
                .unwrap()
                .clone(),
            ..Default::default()
        })
        .unwrap();
    ahjo_relay_engine::Ledger::new(node.root.0.join("runs").join(format!("{id}.ndjson")), &id)
        .append(RunEvent {
            kind: "run_blocked".into(),
            card_id: "fmn_work".into(),
            timestamp: "2026-11-30T00:00:01Z".into(),
            data: json!({"code":"seat_idle_without_sentinel","reason":"seat_idle_without_sentinel: the agent stopped without saying it was done","resume_allowed":true,"resume_policy":"explicit","open_dispatches":[]}).as_object().unwrap().clone(),
            ..Default::default()
        })
        .unwrap();

    let before = node.ledger_text(&id);
    let c = node.start();
    let run = c.run(&id).unwrap();
    assert_eq!(run.status, "blocked");
    assert_eq!(run.block_code, "seat_idle_without_sentinel");
    assert_eq!(node.restart_resumes(&id), 0);
    assert_eq!(node.ledger_text(&id), before);
}

#[test]
fn an_abort_the_node_stop_overtook_waits_for_the_user() {
    let node = Node::new();
    node.agent.slow_to_end.store(true, Ordering::Release);
    let c = node.start();
    let id = node.start_run(&c);
    node.until(&id, "the agent to be working", |events| {
        events.iter().any(|e| e.kind == "seat_dispatch")
    });
    let aborting = {
        let (c, id) = (c.clone(), id.clone());
        std::thread::spawn(move || c.abort(&id, "user", "not needed"))
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while !node.agent.aborting.load(Ordering::Acquire) {
        assert!(
            Instant::now() < deadline,
            "the abort never reached the seat"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    node.stop(c, &id);
    let _ = aborting.join().unwrap();
    let block = node
        .events(&id)
        .into_iter()
        .rev()
        .find(|e| e.kind == "run_blocked")
        .unwrap();
    assert_eq!(block.data["aborted_by"], "user");

    let c = node.start();
    assert_eq!(c.run(&id).unwrap().status, "blocked");
    assert_eq!(node.restart_resumes(&id), 0, "{}", node.ledger_text(&id));
    node.wait_until_told(&c, &id);
    c.abort(&id, "user", "not needed").unwrap();
    assert_eq!(c.run(&id).unwrap().status, "canceled");
    assert_eq!(node.dispatches(&id), 1);
}

/// The node waits five seconds for a seat to let go, then cancels it; an abort
/// given between then and the run's worker ending is the person's, and the
/// next node does not take the run up again by itself (ahjo-hs9).
#[test]
fn an_abort_after_the_node_stop_s_grace_is_kept() {
    let node = Node::new();
    node.agent
        .holds_through_grace
        .store(true, Ordering::Release);
    let c = node.start();
    let id = node.start_run(&c);
    *node.agent.abort_after_grace.lock().unwrap() = Some({
        let (c, id) = (c.clone(), id.clone());
        Box::new(move || {
            let given = {
                let (c, id) = (c.clone(), id.clone());
                std::thread::spawn(move || c.abort(&id, "user", "not needed"))
            };
            let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
            while !given.is_finished() && c.abort_requested_by(&id).is_none() {
                assert!(Instant::now() < deadline, "the abort never answered");
                std::thread::sleep(Duration::from_millis(5));
            }
            given
        })
    });
    c.shutdown(Instant::now() + Duration::from_secs(20))
        .unwrap();
    let aborted = node
        .agent
        .abort_given
        .lock()
        .unwrap()
        .take()
        .expect("the node canceled the seat after its grace")
        .join()
        .unwrap();
    drop(c);
    let run = aborted.unwrap_or_else(|e| panic!("abort refused: {e}\n{}", node.ledger_text(&id)));
    // The run waits for the person, with the abort named on its block.
    assert_eq!(run.status, "blocked", "{}", node.ledger_text(&id));
    let block = node
        .events(&id)
        .into_iter()
        .rev()
        .find(|e| e.kind == "run_blocked")
        .unwrap();
    assert_eq!(block.data["aborted_by"], "user");
    assert_eq!(block.data["resume_policy"], "explicit");

    let c = node.start();
    assert_eq!(c.run(&id).unwrap().status, "blocked");
    assert_eq!(node.restart_resumes(&id), 0, "{}", node.ledger_text(&id));
    assert_eq!(node.dispatches(&id), 1);
}

#[test]
fn a_run_an_older_node_stopped_waits_for_the_user() {
    let node = Node::new();
    let c = node.start();
    let id = node.start_run(&c);
    node.stop(c, &id);
    // Before ahjo-y33 a shutdown block said only that a person resumes it.
    let ledger =
        ahjo_relay_engine::Ledger::new(node.root.0.join("runs").join(format!("{id}.ndjson")), &id);
    let mut block = node
        .events(&id)
        .into_iter()
        .rev()
        .find(|e| e.kind == "run_blocked")
        .unwrap();
    ledger
        .append(RunEvent {
            kind: "run_resumed".into(),
            actor: "user".into(),
            timestamp: "2026-11-30T00:00:00Z".into(),
            data: json!({"resume_mode":"reattach"})
                .as_object()
                .unwrap()
                .clone(),
            ..Default::default()
        })
        .unwrap();
    block.data.insert("resume_policy".into(), "explicit".into());
    ledger
        .append(RunEvent {
            kind: "run_blocked".into(),
            timestamp: "2026-11-30T00:00:01Z".into(),
            data: block.data,
            ..Default::default()
        })
        .unwrap();

    let before = node.ledger_text(&id);
    let c = node.start();
    let run = c.run(&id).unwrap();
    assert_eq!(
        (run.status.as_str(), run.block_code.as_str()),
        ("blocked", "coordinator_shutdown")
    );
    assert_eq!(node.ledger_text(&id), before);
    node.wait_until_told(&c, &id);
}

/// A run Ahjo cannot take up at its start is that run's fault alone: it is
/// named with why, its files stay as they are, and the others go on
/// (ahjo-dt1l).
#[test]
fn a_run_that_cannot_be_taken_up_stops_neither_the_start_nor_the_others() {
    let node = Node::new();
    let c = node.start();
    let id = node.start_run(&c);
    node.stop(c, &id);
    let runs = node.root.0.join("runs");
    let file = |id: &str, end: &str| runs.join(format!("{id}.{end}"));
    let whole = node.ledger_text(&id);
    // The run as a crash leaves it: going, with no word of the stop.
    let going: String = whole
        .lines()
        .take_while(|line| !line.contains("\"seat_cleanup\"") && !line.contains("\"run_blocked\""))
        .map(|line| format!("{line}\n"))
        .collect();
    let copy = |bad: &str, ledger: &str| {
        std::fs::write(file(bad, "ndjson"), ledger.replace(&id, bad)).unwrap();
        for end in ["snapshot.toml", "bindings.toml"] {
            std::fs::copy(file(&id, end), file(bad, end)).unwrap();
        }
    };
    copy("run_torn", &whole[..whole.len() - 9]);
    copy("run_unended", whole.trim_end());
    copy("run_unfrozen", &going);
    std::fs::remove_file(file("run_unfrozen", "snapshot.toml")).unwrap();
    copy("run_unbound", &going);
    std::fs::write(
        file("run_unbound", "bindings.toml"),
        "schema = \"private\"\n",
    )
    .unwrap();
    std::fs::create_dir(file("run_folder", "ndjson")).unwrap();
    // No run could have this name, so it is no run.
    std::fs::write(runs.join("a note.ndjson"), "{\"schema\":4}\n").unwrap();
    let held = || -> BTreeMap<PathBuf, Vec<u8>> {
        std::fs::read_dir(&runs)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| path.is_file() && !path.to_string_lossy().contains(&id))
            .map(|path| (path.clone(), std::fs::read(path).unwrap()))
            .collect()
    };
    let before = held();

    let c = node.start();
    node.agent.finished.store(true, Ordering::Release);
    let run = node.settle(&c, &id);
    node.assert_built_once(&id, &run);
    let unread: BTreeMap<_, _> = c.read_all().unwrap().unread.into_iter().collect();
    assert_eq!(
        unread.keys().collect::<Vec<_>>(),
        [
            "run_folder",
            "run_torn",
            "run_unbound",
            "run_unended",
            "run_unfrozen"
        ]
    );
    for (id, why) in [
        ("run_torn", "run_torn.ndjson, line "),
        ("run_torn", ": cut off before its end. Repair it, or move"),
        (
            "run_unended",
            ": cut off before its end. Repair it, or move",
        ),
        (
            "run_unfrozen",
            "run_unfrozen.snapshot.toml: could not be opened",
        ),
        (
            "run_unbound",
            "run_unbound.bindings.toml: not what Ahjo can read",
        ),
        ("run_folder", "run_folder.ndjson: not a file. Move"),
    ] {
        let said = &unread[id].message;
        assert!(said.contains(why), "{said}");
        assert!(said.ends_with(", then restart the node"), "{said}");
        assert!(!said.contains("private"), "{said}");
        assert!(!said.contains(runs.to_str().unwrap()), "{said}");
    }
    // Nothing goes on with a run that was set aside, nor writes to it.
    assert!(c.abort("run_unfrozen", "user", "").is_err());
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
    assert_eq!(held(), before);
    drop(c);

    // A run put right is taken up by the next start.
    std::fs::copy(
        file(&id, "snapshot.toml"),
        file("run_unfrozen", "snapshot.toml"),
    )
    .unwrap();
    let c = node.start();
    assert!(c.run("run_unfrozen").is_ok());
    // Its worker may still write in the folder that goes now.
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
}

/// Runs that cannot be listed as Ahjo starts were not taken up, so none is
/// read or started until a start lists them; Ahjo itself starts
/// (ahjo-dt1l).
#[test]
fn a_run_folder_that_cannot_be_listed_does_not_stop_the_start() {
    let node = Node::new();
    let c = node.start();
    let id = node.start_run(&c);
    node.stop(c, &id);
    let runs = node.root.0.join("runs");
    let aside = node.root.0.join("aside");
    std::fs::rename(&runs, &aside).unwrap();
    // A file where the folder belongs cannot be listed, for any user.
    std::fs::write(&runs, "").unwrap();
    // Nor can these, which only blocked runs of an older build need.
    let attempts = node.root.0.join("folder-attempts");
    let _ = std::fs::remove_dir_all(&attempts);
    std::fs::write(&attempts, "").unwrap();

    let c = node.start();
    std::fs::remove_file(&runs).unwrap();
    std::fs::rename(&aside, &runs).unwrap();
    let before = node.ledger_text(&id);
    for why in [
        c.read_all().map(|_| ()).unwrap_err().message,
        c.run(&id).map(|_| ()).unwrap_err().message,
        c.start_relay(RunStart {
            relay: "hello".into(),
            input_card_id: "inp_hello".into(),
            expected_rev: 1,
            cwd: node.folder.to_string_lossy().into_owned(),
            inputs: BTreeMap::from([("brief".into(), "hello".into())]),
            ..Default::default()
        })
        .unwrap_err()
        .to_string(),
    ] {
        assert!(why.contains("runs could not be listed"), "{why}");
        assert!(!why.contains(runs.to_str().unwrap()), "{why}");
    }
    assert_eq!(node.ledger_text(&id), before);
    assert_eq!(
        std::fs::read_dir(&runs).unwrap().count(),
        3,
        "a run was started"
    );
    drop(c);
    std::fs::remove_file(&attempts).unwrap();

    let c = node.start();
    node.agent.finished.store(true, Ordering::Release);
    assert_eq!(node.settle(&c, &id).status, "succeeded");
    // Its worker may still write in the folder that goes now.
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
}

/// A client that lost the answer to its start sends it again, and by then the
/// node has started anew beside the run's torn file: the work is not sent out
/// a second time (ahjo-vdko).
#[test]
fn a_start_repeated_after_its_run_was_torn_sends_no_work_again() {
    let node = Node::new();
    let start = || RunStart {
        relay: "hello".into(),
        input_card_id: "inp_hello".into(),
        expected_rev: 1,
        cwd: node.folder.to_string_lossy().into_owned(),
        inputs: BTreeMap::from([("brief".into(), "hello".into())]),
        request_id: "req-1".into(),
        ..Default::default()
    };
    let c = node.start();
    let id = c.start_relay(start()).unwrap();
    node.until(&id, "the step's seat to be dispatched", |events| {
        events.iter().any(|e| e.kind == "seat_dispatch")
    });
    node.stop(c, &id);
    let runs = node.root.0.join("runs");
    let whole = node.ledger_text(&id);
    std::fs::write(runs.join(format!("{id}.ndjson")), &whole[..whole.len() - 9]).unwrap();

    let c = node.start();
    assert!(c.run(&id).is_err());
    assert_eq!(c.start_relay(start()).unwrap(), id);
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
    let ledgers = std::fs::read_dir(&runs)
        .unwrap()
        .filter(|entry| {
            let name = entry.as_ref().unwrap().file_name();
            name.to_string_lossy().ends_with(".ndjson")
        })
        .count();
    assert_eq!(ledgers, 1);
    assert_eq!(node.agent.dispatched.load(Ordering::SeqCst), 1);
}

/// A chat may read why a resume was refused, so the reason names the file and
/// the place, never what is written there, as a parser does (ahjo-ku4s).
#[test]
fn a_resume_refused_over_a_broken_file_quotes_nothing_from_it() {
    let node = Node::new();
    let c = node.start();
    let id = node.start_run(&c);
    node.stop(c, &id);
    node.agent.gone.store(true, Ordering::Release);
    let c = node.start();
    assert_eq!(node.settle(&c, &id).block_code, "seat_gone");
    node.wait_until_told(&c, &id);
    let runs = node.root.0.join("runs");
    let before = node.ledger_text(&id);
    for (end, text, why) in [
        (
            "snapshot.toml",
            "slug = \"private",
            ", line 1, column 16: not valid TOML",
        ),
        (
            "bindings.toml",
            "schema = \"private",
            ", line 1, column 18: not valid TOML",
        ),
        // Valid TOML, of a type that is not the field's.
        (
            "bindings.toml",
            "schema = 1\nrun_id = [\"private\"]\n",
            ": not what Ahjo can read there",
        ),
    ] {
        let file = runs.join(format!("{id}.{end}"));
        let whole = std::fs::read(&file).unwrap();
        std::fs::write(&file, text).unwrap();
        let said = c
            .resume(&id, ResumeRequest::default())
            .unwrap_err()
            .to_string();
        assert!(!said.contains("private"), "{said}");
        assert!(!said.contains(runs.to_str().unwrap()), "{said}");
        assert!(said.contains(&format!("{id}.{end}{why}")), "{said}");
        std::fs::write(&file, whole).unwrap();
    }
    assert_eq!(node.ledger_text(&id), before);
    // Put right, the run goes on.
    c.resume(&id, ResumeRequest::default()).unwrap();
    node.settle(&c, &id);
    // Its worker may still write in the folder that goes now.
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
}
