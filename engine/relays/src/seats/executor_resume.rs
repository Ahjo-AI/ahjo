//! Resuming a step whose seat stopped short: the kept seat is asked to go
//! on once per resume, never more, and a seat that is gone says so.
use crate::{
    AgentSeat, Dispatch, DispatchResult, Executor, OpenDispatch, PublishedTurn, SeatEvent,
    SeatExecutor, SeatFuture, SeatId, SeatSide, TurnWorkspace,
};
use ahjo_relay_model::{Seat, Step};
use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc as stream;

const STOPPED: &str = "seat_idle_without_sentinel: the agent stopped without saying it was done";

/// A seat kept after its first turn stopped short. Each new turn on it takes
/// the next answer; with `gone`, its terminal was closed.
#[derive(Default)]
struct Kept {
    gone: bool,
    /// The first turn's dispatch, when not `dsp_initial`.
    first_id: Option<String>,
    answers: Mutex<VecDeque<DispatchResult>>,
    dispatched: Mutex<Vec<Dispatch>>,
    results: Mutex<HashMap<String, DispatchResult>>,
    streams: Mutex<Vec<stream::Sender<Result<SeatEvent, crate::Error>>>>,
    /// How the first turn ended, when not short of its done line; with
    /// `until_told`, once the seat has been told something.
    first: Option<DispatchResult>,
    until_told: bool,
    /// The seat of the one worker the step leads, which ended meanwhile.
    worker: Option<SeatId>,
    /// The codes the seat refuses what it is told with, one each, and every
    /// text it was sent.
    refusals: Mutex<VecDeque<&'static str>>,
    sent: Mutex<Vec<String>>,
}

fn result(status: &str, text: &str) -> DispatchResult {
    DispatchResult {
        status: status.into(),
        text: text.into(),
    }
}

impl SeatSide for Kept {
    fn dispatch(&self, dispatch: Dispatch) -> SeatFuture<'_, String> {
        Box::pin(async move {
            if self.gone {
                return Err(crate::Error::new("seat_error", "no such session"));
            }
            let answer = self.answers.lock().unwrap().pop_front().unwrap();
            self.results
                .lock()
                .unwrap()
                .insert(dispatch.id.clone(), answer);
            self.dispatched.lock().unwrap().push(dispatch.clone());
            Ok(dispatch.id)
        })
    }
    fn events(
        &self,
        _: &str,
        _: u64,
    ) -> Result<stream::Receiver<Result<SeatEvent, crate::Error>>, crate::Error> {
        let (sender, events) = stream::channel(4);
        if let Some(seat) = &self.worker {
            let data = serde_json::json!({"seat":seat,"brief_path":"brief.md"});
            let prepared = SeatEvent {
                key: "seat-prepared".into(),
                seq: 1,
                kind: "seat_prepared".into(),
                data: data.as_object().unwrap().clone(),
            };
            sender.try_send(Ok(prepared)).unwrap();
        }
        self.streams.lock().unwrap().push(sender);
        Ok(events)
    }
    fn stage(&self, _: &str, _: &str) -> SeatFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }
    fn dispatch_info(&self, id: &str) -> Result<Dispatch, crate::Error> {
        if id == self.first_id.as_deref().unwrap_or("dsp_initial") {
            return Ok(Dispatch {
                id: id.into(),
                run_id: "run_1".into(),
                step_id: "fmn_answer".into(),
                seat_id: "seat_1".into(),
                name: "forget-1-answer".into(),
                harness: "claude-code".into(),
                model: "haiku".into(),
                effort: "low".into(),
                agent: String::new(),
                cwd: PathBuf::from("/w"),
                brief: "Answer.".into(),
                reuse_dispatch: None,
                keep: false,
                run_owned: false,
                environment: String::new(),
                turn: None,
            });
        }
        self.dispatched
            .lock()
            .unwrap()
            .iter()
            .find(|d| d.id == id)
            .cloned()
            .ok_or_else(|| crate::Error::new("seat_error", "unknown dispatch"))
    }
    fn result(&self, id: &str) -> Result<Option<DispatchResult>, crate::Error> {
        if id == self.first_id.as_deref().unwrap_or("dsp_initial") {
            if self.until_told && self.sent.lock().unwrap().len() < 2 {
                return Ok(None);
            }
            let first = self.first.clone();
            return Ok(Some(first.unwrap_or_else(|| result("error", STOPPED))));
        }
        Ok(self.results.lock().unwrap().get(id).cloned())
    }
    fn end_seat(&self, _: &SeatId, _: &str) -> SeatFuture<'_, String> {
        Box::pin(async { Ok("ended".into()) })
    }
    fn seats(&self, _: &str) -> Result<Vec<AgentSeat>, crate::Error> {
        Ok(Vec::new())
    }
    fn seat_alive(&self, _: &SeatId) -> SeatFuture<'_, bool> {
        Box::pin(async { Ok(self.worker.is_none()) })
    }
    fn notify(&self, _: &str, text: &str) -> SeatFuture<'_, ()> {
        self.sent.lock().unwrap().push(text.into());
        let refused = self.refusals.lock().unwrap().pop_front();
        Box::pin(
            async move { refused.map_or(Ok(()), |code| Err(crate::Error::new(code, "not told"))) },
        )
    }
    fn prepare_turn(&self, _: &str, _: &TurnWorkspace) -> SeatFuture<'_, PathBuf> {
        Box::pin(async { Ok(PathBuf::new()) })
    }
    fn publish_turn(&self, _: &str, _: &TurnWorkspace) -> SeatFuture<'_, PublishedTurn> {
        Box::pin(std::future::pending())
    }
}

fn open() -> OpenDispatch {
    OpenDispatch {
        run_id: "run_1".into(),
        dispatch_id: "dsp_initial".into(),
        step_id: "fmn_answer".into(),
        seat_id: "seat_1".into(),
        attempt: 1,
        step: Step {
            id: "fmn_answer".into(),
            formation: ahjo_relay_model::Formation::Solo,
            seats: vec![Seat {
                id: "seat_1".into(),
                ..Default::default()
            }],
            ..Default::default()
        },
        artifact_dir: PathBuf::new(),
        dispatch_data: Default::default(),
        canceled: None,
        stopping: None,
        final_judge: false,
        may_ask_to_go_on: true,
        limits: Default::default(),
        sink: None,
    }
}

fn resume(seats: &Arc<Kept>) -> Result<String, String> {
    reattach(seats, open())
}

fn reattach(seats: &Arc<Kept>, request: OpenDispatch) -> Result<String, String> {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let executor = SeatExecutor::new(seats.clone(), runtime.handle().clone());
    executor
        .reattach(request)
        .map(|done| done.text)
        .map_err(|error| error.message)
}

#[test]
fn a_restart_never_asks_a_seat_that_stopped_short_to_go_on() {
    let seats = Arc::new(Kept::default());
    let error = reattach(
        &seats,
        OpenDispatch {
            may_ask_to_go_on: false,
            ..open()
        },
    )
    .unwrap_err();
    assert!(error.starts_with("seat_idle_without_sentinel"), "{error}");
    assert!(seats.dispatched.lock().unwrap().is_empty());
}

#[test]
fn each_resume_asks_the_kept_seat_to_go_on_once() {
    let seats = Arc::new(Kept::default());
    seats.answers.lock().unwrap().extend([
        result("error", STOPPED),
        result("ok", "<<<AHJO-DONE run-id=run_1 status=ok artifact=x>>>"),
    ]);
    // The first resume's turn stops short again: the step blocks again
    // rather than asking on and on.
    let first = resume(&seats).unwrap_err();
    assert!(first.starts_with("seat_idle_without_sentinel"), "{first}");
    assert_eq!(seats.dispatched.lock().unwrap().len(), 1);
    // The next resume steps over that turn and asks once more.
    assert!(resume(&seats).unwrap().contains("AHJO-DONE"));
    let dispatched = seats.dispatched.lock().unwrap();
    assert_eq!(dispatched.len(), 2);
    for turn in dispatched.iter() {
        assert_eq!(turn.reuse_dispatch.as_deref(), Some("dsp_initial"));
        assert!(turn.brief.starts_with("Answer.\n"), "{}", turn.brief);
        assert!(turn.brief.contains("its run goes on now"));
    }
    assert_ne!(dispatched[0].id, dispatched[1].id);
}

#[test]
fn a_kept_seat_that_was_closed_says_to_run_the_step_again() {
    let seats = Arc::new(Kept {
        gone: true,
        ..Default::default()
    });
    let error = resume(&seats).unwrap_err();
    assert!(
        error.starts_with("seat_gone:") && error.contains("Run the step again"),
        "{error}"
    );
}

const BACK: &str = "seat_quota_spent[2026-12-01T10:00:00Z]: the agent's quota is spent";
const DONE: &str = "<<<AHJO-DONE run-id=run_1 status=ok artifact=x>>>";

/// The timer resumes, so nobody asked for a seat to go on.
fn by_itself() -> OpenDispatch {
    OpenDispatch {
        may_ask_to_go_on: false,
        ..open()
    }
}

#[test]
fn a_seat_goes_on_by_itself_only_once_its_quota_is_back() {
    let spent = crate::quota::error(None, None);
    let seats = Arc::new(Kept {
        first: Some(result("error", &spent)),
        ..Default::default()
    });
    assert_eq!(reattach(&seats, by_itself()).unwrap_err(), spent);
    assert!(seats.dispatched.lock().unwrap().is_empty());

    let seats = Arc::new(Kept {
        first: Some(result("error", BACK)),
        ..Default::default()
    });
    seats.answers.lock().unwrap().push_back(result("ok", DONE));
    assert_eq!(reattach(&seats, by_itself()).unwrap(), DONE);
    assert_eq!(seats.dispatched.lock().unwrap().len(), 1);
}

#[test]
fn a_correction_its_quota_stopped_goes_on_too() {
    let mut request = by_itself();
    request.step.outputs = vec![ahjo_relay_model::Port {
        id: "port_out".into(),
        ..Default::default()
    }];
    // Only an attempt's own first turn owes a correction.
    request.dispatch_id = super::executor::phase_key(&request, "initial");
    let fixed = format!("```ahjo-outputs\n{{\"port_out\":{{\"text\":\"built\"}}}}\n```\n{DONE}");
    let seats = Arc::new(Kept {
        first: Some(result("error", BACK)),
        first_id: Some(request.dispatch_id.clone()),
        ..Default::default()
    });
    seats.answers.lock().unwrap().extend([
        result("ok", DONE),
        result("error", BACK),
        result("ok", &fixed),
    ]);
    assert_eq!(reattach(&seats, request).unwrap(), fixed);
    let dispatched = seats.dispatched.lock().unwrap();
    assert_eq!(dispatched.len(), 3);
    assert!(dispatched[1].brief.contains("was rejected"));
    assert!(dispatched[2].brief.contains("its run goes on now"));
}

/// What a seat is told, against a ledger that refuses a note it has.
fn telling(refusals: &[&'static str], rounds: usize) -> (Vec<String>, usize) {
    let seats = Kept::default();
    seats.refusals.lock().unwrap().extend(refusals);
    let (sink, ledger) = ledger();
    let limits = warned();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    // A second round of notes is a node that took the dispatch up again.
    for _ in 0..2 {
        let mut telling = super::telling::Telling {
            seats: &seats,
            dispatch: "dsp_initial",
            seat: "seat_1",
            node: "",
            limits: &limits,
            workers: Vec::new(),
            sink: &sink,
            state: Default::default(),
        };
        for _ in 0..rounds {
            runtime.block_on(telling.tell());
        }
    }
    drop(sink);
    (seats.sent.into_inner().unwrap(), ledger.join().unwrap())
}

fn warned() -> crate::AttemptLimits {
    crate::AttemptLimits {
        warnings: vec![crate::LimitWarning {
            limit_id: "lim_1".into(),
            text: "5 min left".into(),
            relay: false,
            at: std::time::SystemTime::UNIX_EPOCH,
        }],
        ..Default::default()
    }
}

/// A sink that takes each note once, and how many it took.
fn ledger() -> (crate::ExecutionSink, std::thread::JoinHandle<usize>) {
    let (sender, notes) = std::sync::mpsc::channel::<crate::executor::PendingEvent>();
    let ledger = std::thread::spawn(move || {
        let mut taken = std::collections::HashSet::new();
        for note in notes {
            let new = taken.insert((note.event.kind, note.event.seat_id));
            let _ = note.ack.send(new.then_some(()).ok_or("told".into()));
        }
        taken.len()
    });
    (crate::ExecutionSink { sender }, ledger)
}

#[test]
fn a_note_waits_for_a_seat_that_asks_and_is_never_sent_twice() {
    // Asked twice, then told; the third round and the next node add nothing.
    let asks = crate::SEAT_ASKS;
    let (sent, taken) = telling(&[asks, asks], 4);
    assert_eq!((sent.len(), taken), (3, 1));
    // In the seat already, or refused for another reason: once is all.
    for code in [crate::SEAT_UNSENT, "seat_error"] {
        let (sent, taken) = telling(&[code], 3);
        assert_eq!((sent.len(), taken), (1, 1), "{code}");
    }
}

#[test]
fn a_seat_taken_up_after_a_restart_is_warned_once_it_has_its_answer() {
    let seats = Arc::new(Kept {
        first: Some(result("ok", DONE)),
        until_told: true,
        ..Default::default()
    });
    (seats.refusals.lock().unwrap()).push_back(crate::SEAT_ASKS);
    let (sink, ledger) = ledger();
    let request = OpenDispatch {
        limits: warned(),
        sink: Some(sink),
        ..by_itself()
    };
    assert_eq!(reattach(&seats, request).unwrap(), DONE);
    assert_eq!(*seats.sent.lock().unwrap(), ["5 min left"; 2]);
    assert_eq!(ledger.join().unwrap(), 1);
}

#[test]
fn a_lead_taken_up_after_a_restart_is_told_which_worker_is_gone() {
    let seats = Arc::new(Kept {
        first: Some(result("ok", DONE)),
        until_told: true,
        worker: Some(SeatId {
            node: "local".into(),
            session_name: "build-helper".into(),
            session: ahjo_term::SessionRef {
                session_id: "$1".into(),
                pane_id: 1,
                generation: ahjo_term::Generation {
                    pid: 1,
                    start_time: 1,
                },
            },
            cwd: None,
        }),
        ..Default::default()
    });
    (seats.refusals.lock().unwrap()).push_back(crate::SEAT_ASKS);
    let (sink, ledger) = ledger();
    let mut request = OpenDispatch {
        sink: Some(sink),
        ..by_itself()
    };
    request.step.seats[0].lead = true;
    request.step.seats.push(Seat {
        id: "seat_2".into(),
        ..Default::default()
    });
    assert_eq!(reattach(&seats, request).unwrap(), DONE);
    let told = "Worker seat_2 (session build-helper) is gone. Continue without that worker.";
    assert_eq!(*seats.sent.lock().unwrap(), [told; 2]);
    assert_eq!(ledger.join().unwrap(), 1);
}
