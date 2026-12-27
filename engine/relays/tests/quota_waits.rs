//! A run whose agent's quota is spent waits until it is back and goes on by
//! itself then: once for each stop, also when the node starts again
//! meanwhile, and never a run that waits for a person (ahjo-88tt.19).
#[allow(dead_code)]
mod run_support;

use ahjo_relay_engine::{
    Coordinator, Error, ExecutionEvent, ExecutionSink, Executor, OpenDispatch, RunEvent,
    RunSettings, StepExecution, StepResult,
};
use ahjo_relay_model::{ResumeRequest, RunProjection, RunStart, Step};
use run_support::Scratch;
use serde_json::json;
use std::{
    collections::{BTreeMap, VecDeque},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

/// The run's seats: each turn takes the next error of its step, and answers
/// once there is none.
#[derive(Clone, Default)]
struct Seat(Arc<Mutex<BTreeMap<String, VecDeque<String>>>>);

impl Seat {
    fn turn(&self, step: &Step) -> Result<StepResult, Error> {
        let next = (self.0.lock().unwrap().get_mut(&step.id)).and_then(VecDeque::pop_front);
        if let Some(error) = next {
            return Err(Error::new("executor_error", error));
        }
        Ok(StepResult {
            status: "done".into(),
            text: "built".into(),
            outputs: (step.outputs.iter())
                .map(|port| (port.id.clone(), json!({"text":"built"})))
                .collect(),
        })
    }
}

impl Executor for Seat {
    fn execute_step(
        &self,
        request: StepExecution,
        sink: ExecutionSink,
    ) -> Result<StepResult, Error> {
        let seat = &request.step.seats[0].id;
        let dispatch = json!({"dispatch_id":format!("dsp_{seat}_{}", request.attempt)});
        sink.emit(ExecutionEvent {
            kind: "seat_dispatch".into(),
            seat_id: seat.clone(),
            data: dispatch.as_object().unwrap().clone(),
        })?;
        if request.step.id == BESIDE {
            // Either error stops the run the same way, whichever is first.
            std::thread::sleep(Duration::from_millis(200));
        }
        self.turn(&request.step)
    }
    fn reattach(&self, dispatch: OpenDispatch) -> Result<StepResult, Error> {
        self.turn(&dispatch.step)
    }
}

/// What a seat says whose quota is back this long from now.
fn spent(back_in: Duration) -> String {
    let at = (OffsetDateTime::now_utc() + back_in)
        .format(&Rfc3339)
        .unwrap();
    format!("seat_quota_spent[{at}]: the agent's quota is spent")
}

/// What a seat says that was not told when its quota is back, a while ago.
fn spent_until_who_knows() -> String {
    let at = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    format!("seat_quota_spent[try {at}]: the agent's quota is spent")
}

const ASKS: &str = "seat_idle_without_sentinel: the agent stopped to ask something";
const LONG: Duration = Duration::from_secs(3600);
const SOON: Duration = Duration::from_millis(1500);

/// The relay's one step, and the one [`beside`] puts next to it.
const WORK: &str = "fmn_work";
const BESIDE: &str = "fmn_beside";

/// Gives the relay a second step that works at the same time as its first.
fn beside(node: &Node) {
    let path = node.root.0.join("relays/hello.relay.toml");
    let relay = std::fs::read_to_string(&path).unwrap();
    let work = relay.split("[[step]]").nth(1).unwrap();
    let work = work.split("[[end]]").next().unwrap();
    let work = work.split("[[wire]]").next().unwrap();
    let beside = work
        .replace(WORK, BESIDE)
        .replace("seat_work", "seat_beside")
        .replace("port_in", "port_beside_in")
        .replace("port_out", "port_beside_out");
    let wire = |id: &str, from: &str, to: &str| {
        format!("\n[[wire]]\nid = \"{id}\"\nfrom = \"{from}\"\nto = \"{to}\"\n")
    };
    let to = wire("edge_to", "inp_hello:out", "fmn_beside:port_beside_in");
    let from = wire("edge_from", "fmn_beside:port_beside_out", "end_done:in");
    std::fs::write(path, format!("{relay}\n[[step]]{beside}{to}{from}")).unwrap();
}

struct Node {
    root: Scratch,
    seat: Seat,
}

impl Node {
    fn new(turns: &[String]) -> Self {
        let node = Self {
            root: Scratch::new(),
            seat: Seat::default(),
        };
        node.then(turns);
        node
    }
    fn then(&self, turns: &[String]) {
        self.then_of(WORK, turns);
    }
    fn then_of(&self, step: &str, turns: &[String]) {
        let mut seats = self.seat.0.lock().unwrap();
        (seats.entry(step.into()).or_default()).extend(turns.iter().cloned());
    }
    fn try_open(&self) -> Result<Coordinator, Error> {
        let seat = Box::new(self.seat.clone());
        Coordinator::open(&self.root.0, RunSettings::default(), seat)
    }
    fn start(&self, c: &Coordinator) -> String {
        c.start_relay(RunStart {
            relay: "hello".into(),
            input_card_id: "inp_hello".into(),
            expected_rev: 1,
            inputs: BTreeMap::from([("brief".into(), "hello".into())]),
            ..Default::default()
        })
        .unwrap()
    }
    fn events(&self, id: &str) -> Vec<RunEvent> {
        ahjo_relay_engine::Ledger::new(self.root.0.join(format!("runs/{id}.ndjson")), id)
            .read()
            .unwrap()
    }
    fn count(&self, id: &str, kind: &str) -> usize {
        self.events(id).iter().filter(|e| e.kind == kind).count()
    }
    /// The run once it is `status` for the `blocks`th block.
    fn until(&self, c: &Coordinator, id: &str, status: &str, blocks: usize) -> RunProjection {
        let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
        loop {
            let run = c.run(id).unwrap();
            if run.status == status && self.count(id, "run_blocked") == blocks {
                return run;
            }
            assert!(
                Instant::now() < deadline,
                "not {status}: {:#?}",
                self.events(id)
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    fn stop(&self, c: Coordinator) {
        c.shutdown(Instant::now() + Duration::from_secs(10))
            .unwrap();
    }
}

/// A person resumes, once the run's worker has let go of it.
fn resume(c: &Coordinator, id: &str) {
    let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
    let request = ResumeRequest {
        actor: "user".into(),
        ..Default::default()
    };
    while let Err(error) = c.resume(id, request.clone()) {
        assert!(
            error.code == "conflict" && Instant::now() < deadline,
            "{error}"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_run_goes_on_each_time_its_quota_is_back_and_asks_nobody() {
    let node = Node::new(&[spent(SOON)]);
    let c = node.try_open().unwrap();
    let id = node.start(&c);
    let run = node.until(&c, &id, "blocked", 1);
    assert_eq!(run.block_code, "seat_quota_spent");
    assert!(run.resume_allowed && !run.needs_you());
    let at = OffsetDateTime::parse(&run.resume_at, &Rfc3339).unwrap();
    assert!(c.summaries(None, true).unwrap().runs.is_empty());
    // Spent again: it waits again.
    node.then(&[spent(SOON * 2)]);
    node.until(&c, &id, "blocked", 2);
    let run = node.until(&c, &id, "succeeded", 2);
    assert!(run.resume_at.is_empty());
    let events = node.events(&id);
    let resumes: Vec<_> = events.iter().filter(|e| e.kind == "run_resumed").collect();
    assert_eq!(resumes.len(), 2);
    assert!(resumes.iter().all(|e| e.actor == "ahjo:quota"));
    let first = OffsetDateTime::parse(&resumes[0].timestamp, &Rfc3339).unwrap();
    assert!(first >= at, "resumed at {first}, before {at}");
    // The same seat and the same attempt, all along.
    assert_eq!(node.count(&id, "seat_dispatch"), 1);
    let asks = c.notifications(&id).unwrap();
    assert!(asks.iter().all(|ask| ask["kind"] == "final"), "{asks:?}");
}

#[test]
fn a_node_that_starts_again_waits_on() {
    let node = Node::new(&[spent(SOON * 2)]);
    let c = node.try_open().unwrap();
    let id = node.start(&c);
    let at = node.until(&c, &id, "blocked", 1).resume_at;
    node.stop(c);
    let c = node.try_open().unwrap();
    // Unless the start itself took longer than the wait.
    let run = c.run(&id).unwrap();
    let now = OffsetDateTime::now_utc().format(&Rfc3339).unwrap();
    assert!(run.resume_at == at || now > at, "{run:?}");
    node.until(&c, &id, "succeeded", 1);
    node.stop(c);

    // One whose time passed while no node ran goes on at once.
    node.then(&[spent(SOON)]);
    let c = node.try_open().unwrap();
    let id = node.start(&c);
    node.until(&c, &id, "blocked", 1);
    node.stop(c);
    std::thread::sleep(SOON);
    let c = node.try_open().unwrap();
    node.until(&c, &id, "succeeded", 1);
    assert_eq!(node.count(&id, "run_resumed"), 1);
}

#[test]
fn a_stop_is_never_resumed_twice() {
    let node = Node::new(&[spent(SOON)]);
    let c = node.try_open().unwrap();
    let id = node.start(&c);
    node.until(&c, &id, "blocked", 1);
    // A second node on the same runs is refused, so only one waits.
    assert!(node.try_open().is_err());
    // People and the timer race for the one block, and one of them wins.
    let until = Instant::now() + SOON * 2;
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while Instant::now() < until {
                    let _ = c.resume(&id, ResumeRequest::default());
                }
            });
        }
    });
    node.until(&c, &id, "succeeded", 1);
    assert_eq!(node.count(&id, "run_resumed"), 1);
    assert_eq!(node.count(&id, "seat_dispatch"), 1);
}

#[test]
fn a_person_may_try_sooner_without_losing_the_seat() {
    let node = Node::new(&[spent(LONG), spent(LONG)]);
    let c = node.try_open().unwrap();
    let id = node.start(&c);
    node.until(&c, &id, "blocked", 1);
    resume(&c, &id);
    let run = node.until(&c, &id, "blocked", 2);
    assert!(!run.needs_you());
    resume(&c, &id);
    node.until(&c, &id, "succeeded", 2);
    assert_eq!(node.count(&id, "seat_dispatch"), 1);
    assert_eq!(node.count(&id, "card_started"), 2, "input and one attempt");
}

#[test]
fn a_run_that_waits_for_a_person_is_never_resumed_by_the_clock() {
    let node = Node::new(&[spent(SOON), ASKS.into()]);
    let c = node.try_open().unwrap();
    let id = node.start(&c);
    node.until(&c, &id, "blocked", 1);
    // A person resumed it before its time, and now it asks them.
    resume(&c, &id);
    let run = node.until(&c, &id, "blocked", 2);
    assert!(run.needs_you());
    std::thread::sleep(SOON * 2);
    assert_eq!(node.count(&id, "run_resumed"), 1);
    // Nor does the next node resume it.
    node.stop(c);
    let c = node.try_open().unwrap();
    std::thread::sleep(Duration::from_millis(200));
    assert!(c.run(&id).unwrap().needs_you());
    // An ended run stays ended after its time, too.
    node.then(&[spent(SOON)]);
    let id = node.start(&c);
    node.until(&c, &id, "blocked", 1);
    c.abort(&id, "user", "enough").unwrap();
    std::thread::sleep(SOON * 2);
    assert_eq!(c.run(&id).unwrap().status, "canceled");
    assert_eq!(node.count(&id, "run_resumed"), 0);
}

#[test]
fn a_seat_that_asks_is_heard_beside_one_whose_quota_is_spent() {
    for asks in [WORK, BESIDE] {
        let waits = if asks == WORK { BESIDE } else { WORK };
        let node = Node::new(&[]);
        beside(&node);
        node.then_of(asks, &[ASKS.into()]);
        node.then_of(waits, &[spent(LONG), spent(LONG)]);
        let c = node.try_open().unwrap();
        let id = node.start(&c);
        let run = node.until(&c, &id, "blocked", 1);
        assert!(run.needs_you(), "{asks}: {run:?}");
        assert_eq!(run.block_code, "seat_idle_without_sentinel");
        let block = node.events(&id).pop().unwrap();
        assert_eq!(block.data["blocked_card_id"], asks);
        let reason = block.data["reason"].as_str().unwrap();
        assert!(reason.contains("stopped to ask something"), "{reason}");
        assert_eq!(c.notifications(&id).unwrap().len(), 1);
        // Resumed, the other waits on, and both keep their seats.
        resume(&c, &id);
        assert!(!node.until(&c, &id, "blocked", 2).needs_you());
        resume(&c, &id);
        node.until(&c, &id, "succeeded", 2);
        assert_eq!(node.count(&id, "seat_dispatch"), 2);
    }
}

#[test]
fn a_run_that_could_not_go_on_when_its_quota_was_back_waits_for_a_person() {
    let node = Node::new(&[spent(SOON * 2)]);
    let c = node.try_open().unwrap();
    let id = node.start(&c);
    node.until(&c, &id, "blocked", 1);
    let bindings = node.root.0.join(format!("runs/{id}.bindings.toml"));
    let sound = std::fs::read(&bindings).unwrap();
    std::fs::write(&bindings, "x = [").unwrap();
    let run = node.until(&c, &id, "blocked", 2);
    assert!(run.needs_you() && run.resume_allowed, "{run:?}");
    let block = node.events(&id).pop().unwrap();
    let reason = block.data["reason"].as_str().unwrap();
    assert!(reason.contains("could not go on"), "{reason}");
    assert!(reason.contains("TOML"), "{reason}");
    assert_eq!(c.notifications(&id).unwrap().len(), 1);
    // Mended, the seat is still there to go on.
    std::fs::write(&bindings, sound).unwrap();
    resume(&c, &id);
    node.until(&c, &id, "succeeded", 2);
    assert_eq!(node.count(&id, "seat_dispatch"), 1);
}

#[test]
fn a_quota_nobody_knows_the_end_of_is_tried_twelve_times() {
    let node = Node::new(&vec![spent_until_who_knows(); 14]);
    let c = node.try_open().unwrap();
    let id = node.start(&c);
    let run = node.until(&c, &id, "blocked", 13);
    assert_eq!(node.count(&id, "run_resumed"), 12);
    assert!(run.needs_you(), "{run:?}");
    let block = node.events(&id).pop().unwrap();
    let reason = block.data["reason"].as_str().unwrap();
    assert!(reason.contains("12 times"), "{reason}");
    // A person's resume counts afresh, and the seat is still the same.
    resume(&c, &id);
    node.until(&c, &id, "succeeded", 14);
    assert_eq!(node.count(&id, "seat_dispatch"), 1);

    // One that says when is waited for, however often.
    let node = Node::new(&vec![spent(Duration::ZERO); 14]);
    let c = node.try_open().unwrap();
    let id = node.start(&c);
    node.until(&c, &id, "succeeded", 14);
}
