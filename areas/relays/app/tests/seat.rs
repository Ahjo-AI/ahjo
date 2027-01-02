#![cfg(unix)]
use ahjo_app_kit::{Ask, Host, Mounted, Page, ask::Answers, mount};
use ahjo_core::NodeId;
use ahjo_core::TypedCommand;
use ahjo_node_kit::{Area, Built, Command, Effect, Listing, Setup};
use ahjo_relay_engine::{
    ExecutionEvent, ExecutionSink, Executor, LabExecutor, StepExecution, StepResult,
};
use ahjo_terminals_contract::commands::{SessionRead, SessionReadout, SessionSend, SessionSent};
use ahjo_terminals_contract::drawn::{SeatsDrawn, Showing};
use ahjo_terminals_contract::{
    HALF_WRITTEN, NO_AGENT, NOT_SUBMITTED, PANE_INPUT_BLOCKED, Session, SessionList,
};
use ahjo_testkit::app::{click, until};
use ahjo_testkit::{
    node::Node,
    sessions::{self, FakeSessions},
};
use gpui::{App, Context, IntoElement, ParentElement, TestAppContext, Window, div};
use serde_json::json;
use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

/// What one test's node answers to and saw.
#[derive(Default)]
struct Lab {
    sessions: OnceLock<Arc<FakeSessions>>,
    node: OnceLock<String>,
    release: Mutex<Option<mpsc::Receiver<()>>>,
    /// What was written into a seat's session, as `(session, text)`.
    written: Mutex<Vec<(String, String)>>,
    /// The agent has quit: what is not for an agent alone goes to its shell.
    has_quit: AtomicBool,
    /// tmux takes the keyboard as a message goes in: it stays unsent.
    withholds_enter: AtomicBool,
    /// What stands unsent in the agent's composer. Nothing goes in over it.
    draft: Mutex<Option<String>>,
    /// A send is answered only once this is let go.
    is_held: AtomicBool,
    /// How often a seat's screen was read.
    reads: AtomicUsize,
}
impl Lab {
    fn node(&self) -> NodeId {
        NodeId(self.node.get().expect("the node started").clone())
    }
}
/// What the toy terminal page was asked to reveal, in this test's app.
#[derive(Clone, Default)]
struct Opened(Arc<Mutex<Vec<Ask>>>);
impl gpui::Global for Opened {}
/// What a seat's session shows, as the terminals area would read it.
const SCREEN: &str =
    "● Read(src/drafts/autosave.rs)\n  ⎿  Read 131 lines\n\n> fixing the save order";
/// The terminals area's read and send, as a seat's session answers them.
struct Screens(Arc<Lab>);
impl Area for Screens {
    fn commands(&self) -> Vec<Command> {
        let (lab, sent) = (self.0.clone(), self.0.clone());
        vec![
            Command::for_request(Effect::Reads, move |read: SessionRead| {
                let lab = lab.clone();
                async move {
                    lab.reads.fetch_add(1, Ordering::SeqCst);
                    Ok(SessionReadout {
                        node: lab.node(),
                        session: read.session,
                        pane: 1,
                        cut: None,
                        next_cursor: None,
                        input_blocked: None,
                        answered_at: None,
                        maybe_old: None,
                        text: SCREEN.into(),
                    })
                }
            }),
            Command::for_request(Effect::Writes, move |send: SessionSend| {
                let lab = sent.clone();
                async move {
                    if lab.has_quit.load(Ordering::SeqCst) && send.agent_only == Some(true) {
                        while lab.is_held.load(Ordering::SeqCst) {
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                        return Err(ahjo_core::Error::new(NO_AGENT, "its agent has quit"));
                    }
                    if lab.draft.lock().unwrap().is_some() {
                        let why = format!("the user has a {HALF_WRITTEN}");
                        return Err(ahjo_core::Error::new(PANE_INPUT_BLOCKED, why));
                    }
                    let withheld = lab.withholds_enter.load(Ordering::SeqCst);
                    if withheld {
                        *lab.draft.lock().unwrap() = Some(send.text.clone());
                    }
                    lab.written
                        .lock()
                        .unwrap()
                        .push((send.session.clone(), send.text));
                    while lab.is_held.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(5)).await;
                    }
                    if withheld {
                        let why = "the text is in the pane, unsent";
                        return Err(ahjo_core::Error::new(NOT_SUBMITTED, why));
                    }
                    Ok(SessionSent {
                        node: lab.node(),
                        session: send.session,
                        pane: 1,
                        sent: true,
                    })
                }
            }),
        ]
    }
}
fn screens(lab: &Arc<Lab>) -> Listing {
    let lab = lab.clone();
    Listing {
        name: "test-screens",
        kinds: &[],
        commands: &[SessionRead::NAME, SessionSend::NAME],
        build: Box::leak(Box::new(move |_: &Setup| Built::now(Screens(lab.clone())))),
    }
}
struct ToyTerminal(Opened);
impl gpui::Render for ToyTerminal {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child("Terminal")
    }
}
impl Page for ToyTerminal {
    const ID: &'static str = "toy-terminal";
    const TITLE: &'static str = "Terminal";
    const ANSWERS: &'static [Answers] = &[Answers::Reveal("session")];
    fn answer(&mut self, ask: Ask, _: &'static str, _: &mut Window, _: &mut Context<Self>) {
        self.0.0.lock().unwrap().push(ask);
    }
}
fn terminal(host: Host, window: &mut Window, cx: &mut App) -> Mounted {
    let opened = cx.global::<Opened>().clone();
    mount(host, window, cx, |_, _, _| ToyTerminal(opened))
}
struct SeatLab(Arc<Lab>);
impl Executor for SeatLab {
    fn execute_step(
        &self,
        request: StepExecution,
        sink: ExecutionSink,
    ) -> Result<StepResult, ahjo_core::Error> {
        let sessions = self.0.sessions.get().expect("fake Sessions").clone();
        let name = format!("seat-{}", request.step.id);
        let session = sessions.add(&name);
        let seat = request.step.seats[0].id.clone();
        let node = self.0.node().0;
        sink.emit(ExecutionEvent {
            kind: "seat_created".into(),
            seat_id: seat.clone(),
            data:
                json!({"node":node,"session_name":name,"session_id":session,"dispatch_id":"lab-seat"})
                    .as_object()
                    .unwrap()
                    .clone(),
        })?;
        let receiver = self.0.release.lock().unwrap().take().unwrap();
        receiver
            .recv_timeout(Duration::from_secs(120))
            .map_err(|e| ahjo_core::Error::new("test", e.to_string()))?;
        let result = LabExecutor.execute_step(request, sink.clone())?;
        sink.emit(ExecutionEvent {
            kind: "seat_cleanup".into(),
            seat_id: seat,
            data: json!({"session_name":name,"outcome":"ended","cause":"run_final"})
                .as_object()
                .unwrap()
                .clone(),
        })?;
        Ok(result)
    }
}
fn relays(lab: &Arc<Lab>) -> Listing {
    let lab = lab.clone();
    Listing {
        build: Box::leak(Box::new(move |setup: &Setup| {
            ahjo_relays::build_with_executor(setup, Some(Box::new(SeatLab(lab.clone()))))
        })),
        ..ahjo_relays::LISTING
    }
}
struct Running {
    url: String,
    node: String,
    run: String,
    session: String,
    seq: u64,
    lab: Arc<Lab>,
    release: Option<mpsc::Sender<()>>,
    stop: mpsc::Sender<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Running {
    fn drop(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
        let _ = self.stop.send(());
        if let Some(thread) = self.thread.take() {
            thread.join().unwrap();
        }
    }
}
fn start() -> Running {
    let (ready, wait) = mpsc::channel();
    let (stop, stopped) = mpsc::channel();
    let (release, receiver) = mpsc::channel();
    let lab = Arc::new(Lab::default());
    *lab.release.lock().unwrap() = Some(receiver);
    let areas = [
        sessions::LISTING,
        ahjo_issue::LISTING,
        relays(&lab),
        screens(&lab),
    ];
    let held = lab.clone();
    let thread = std::thread::spawn(move || {
        tokio::runtime::Runtime::new().unwrap().block_on(async move {
        let node = Node::start(&areas, "").await.unwrap();
        assert!(held.sessions.set(node.fake_sessions()).is_ok());
        held.node.set(node.id()).unwrap();
        let dir = node.dir().join("relays/relays");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hello.relay.toml"), include_str!("fixtures/solo-lab.relay.toml")).unwrap();
        let start = node.call("relay_run", json!({"relay":"hello","input":"inp_hello","inputs":{"brief":"ship"},"cwd":node.dir()})).await.unwrap();
        let run = start["run_id"].as_str().unwrap().to_owned();
        let deadline = Instant::now() + Duration::from_secs(15);
        let (seq, session) = loop {
            let status = node.call("run_show", json!({"run":run,"events":true})).await.unwrap();
            if let Some(event) = status["events"].as_array().unwrap().iter().find(|event| event["type"] == "seat_created") {
                break (event["seq"].as_u64().unwrap(), event["session_id"].as_str().unwrap().to_owned());
            }
            assert!(Instant::now() < deadline, "seat not recorded: {status}");
            tokio::time::sleep(Duration::from_millis(10)).await;
        };
        ready.send((node.url(), node.id(), run, session, seq)).unwrap();
        while stopped.try_recv().is_err() { tokio::time::sleep(Duration::from_millis(20)).await; }
        node.stop().await;
    })
    });
    let (url, node, run, session, seq) = wait.recv_timeout(Duration::from_secs(20)).unwrap();
    Running {
        url,
        node,
        run,
        session,
        seq,
        lab,
        release: Some(release),
        stop,
        thread: Some(thread),
    }
}
#[gpui::test]
fn step_and_run_bar_open_the_owned_session_and_disable_ended_seats(cx: &mut TestAppContext) {
    let opened = Opened::default();
    cx.update(|cx| cx.set_global(opened.clone()));
    let mut running = start();
    cx.executor().allow_parking();
    cx.update(|cx| {
        ahjo_app_shell::prepare(cx);
        cx.set_app_identity("io.ahjo.seat-test", "Ahjo seat test");
    });
    let settings = std::env::temp_dir()
        .join(format!("ahjo-seat-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build, terminal],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    shell.update(cx, |shell, cx| {
        Host::new(shell.hub())
            .for_page("test", &[])
            .ask(
                Ask::Reveal {
                    what: "relay".into(),
                    id: "hello".into(),
                    node: Some(NodeId(running.node.clone())),
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap()
    });
    until(cx, "relay on its board", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    click(cx, "relay-card-fmn_work");
    let step = format!(
        "step-seat-{}-{}-live-seat-fmn_work",
        running.run, running.seq
    );
    until(cx, "live step seat", |cx| {
        cx.debug_bounds(Box::leak(step.clone().into_boxed_str()))
            .is_some()
    });
    click(cx, &step);
    until(cx, "step terminal ask", |_| {
        !opened.0.lock().unwrap().is_empty()
    });
    let expected = Ask::Reveal {
        what: "session".into(),
        id: running.session.clone(),
        node: Some(NodeId(running.node.clone())),
        part: None,
        beside: true,
    };
    assert_eq!(opened.0.lock().unwrap().last().unwrap(), &expected);
    shell.update(cx, |shell, cx| {
        Host::new(shell.hub())
            .for_page("test", &[])
            .ask(
                Ask::Reveal {
                    what: "run".into(),
                    id: running.run.clone(),
                    node: Some(NodeId(running.node.clone())),
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap()
    });
    let bar = format!(
        "flow-fmn_work-seat-{}-{}-live-seat-fmn_work",
        running.run, running.seq
    );
    until(cx, "live run seat", |cx| {
        cx.debug_bounds(Box::leak(bar.clone().into_boxed_str()))
            .is_some()
    });
    click(cx, &bar);
    until(cx, "bar terminal ask", |_| {
        opened.0.lock().unwrap().len() == 2
    });
    assert_eq!(opened.0.lock().unwrap().last().unwrap(), &expected);
    running.release.take().unwrap().send(()).unwrap();
    shell.update(cx, |shell, cx| {
        Host::new(shell.hub())
            .for_page("test", &[])
            .ask(
                Ask::Reveal {
                    what: "run".into(),
                    id: running.run.clone(),
                    node: Some(NodeId(running.node.clone())),
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap();
    });
    // An ended seat offers no session to open.
    until(cx, "ended seat", |cx| {
        cx.debug_bounds(Box::leak(bar.clone().into_boxed_str()))
            .is_none()
            && cx.debug_bounds("run-step-fmn_work-done").is_some()
    });
    cx.run_until_parked();
    assert_eq!(
        opened.0.lock().unwrap().len(),
        2,
        "ended seat must not open a terminal"
    );
    shell.update(cx, |shell, cx| {
        Host::new(shell.hub())
            .for_page("test", &[])
            .ask(
                Ask::Reveal {
                    what: "relay".into(),
                    id: "hello".into(),
                    node: Some(NodeId(running.node.clone())),
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap();
    });
    until(cx, "relay after run", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    click(cx, "relay-card-fmn_work");
    let step_ended = format!(
        "step-seat-{}-{}-ended-seat-fmn_work",
        running.run, running.seq
    );
    until(cx, "step editor", |cx| {
        cx.debug_bounds("step-save").is_some()
    });
    assert!(
        cx.debug_bounds(Box::leak(step_ended.into_boxed_str()))
            .is_none(),
        "the step editor offers only seats that can still be opened"
    );
}

#[gpui::test]
fn a_running_steps_panel_shows_its_seat_live_and_writes_to_it(cx: &mut TestAppContext) {
    let opened = Opened::default();
    cx.update(|cx| cx.set_global(opened.clone()));
    let mut running = start();
    cx.executor().allow_parking();
    cx.update(|cx| {
        ahjo_app_shell::prepare(cx);
        cx.set_app_identity("io.ahjo.seat-panel-test", "Ahjo seat panel test");
    });
    let settings = std::env::temp_dir()
        .join(format!("ahjo-seat-panel-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build, terminal],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    shell.update(cx, |shell, cx| {
        Host::new(shell.hub())
            .for_page("test", &[])
            .ask(
                Ask::Reveal {
                    what: "run".into(),
                    id: running.run.clone(),
                    node: Some(NodeId(running.node.clone())),
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap()
    });
    until(cx, "the run's view", |cx| {
        cx.debug_bounds("run-graph").is_some()
    });
    click(cx, "run-graph");
    // The input says where the run came in, with its ▶.
    until(cx, "the run's board", |cx| {
        cx.debug_bounds("canvas-play-inp_hello").is_some()
    });
    // The step opens its details beside it, its seat named; its letter O
    // opens its panel at the window's edge: its seat, what its session
    // shows, and its attempt under way.
    click(cx, "relay-card-fmn_work");
    until(cx, "the step's card", |cx| {
        cx.debug_bounds("run-details").is_some()
            && cx.debug_bounds("run-details-seat-seat_work").is_some()
    });
    cx.simulate_keystrokes("o");
    until(cx, "the step's panel", |cx| {
        cx.debug_bounds("run-seat-screen-seat_work").is_some()
            && cx.debug_bounds("run-attempt-1").is_some()
    });
    assert!(cx.debug_bounds("card-panel").is_some());
    // The page says whose screen the panel draws, for a report to name.
    let host = shell.read_with(cx, |s, _| Host::new(s.hub()));
    let seats = cx.update(|_, cx| host.model::<SeatsDrawn>(cx)).unwrap();
    let drawn = |cx: &mut gpui::VisualTestContext| {
        let showing = Showing {
            page: Some("relays"),
            left_column: true,
            layers: &[],
            panel: &["relays/card".to_string()],
        };
        seats.read_with(cx, |s, _| s.0.shown(showing))
    };
    let named: Vec<_> = (drawn(cx).into_iter()).map(|d| (d.node, d.name)).collect();
    assert_eq!(named, [(running.node.clone(), "seat-fmn_work".to_string())]);
    assert!(
        cx.debug_bounds("attempts-window").is_none(),
        "the step no longer opens the attempts window over the board"
    );
    // What it is told goes into its session.
    click(cx, "run-seat-message-seat_work");
    cx.simulate_input("Check the save order first");
    click(cx, "run-seat-send-seat_work");
    until(cx, "the message written", |_| {
        !running.lab.written.lock().unwrap().is_empty()
    });
    assert_eq!(
        running.lab.written.lock().unwrap().last().unwrap(),
        &(running.session.clone(), "Check the save order first".into())
    );
    // What is written while that is on its way is a message of its own.
    running.lab.is_held.store(true, Ordering::SeqCst);
    let written = |running: &Running| -> Vec<String> {
        let written = running.lab.written.lock().unwrap();
        written.iter().map(|(_, text)| text.clone()).collect()
    };
    click(cx, "run-seat-message-seat_work");
    cx.simulate_input("Then the names");
    cx.simulate_keystrokes("enter");
    until(cx, "the next on its way", |_| written(&running).len() == 2);
    cx.simulate_input("And the tests");
    let reads = running.lab.reads.load(Ordering::SeqCst);
    running.lab.is_held.store(false, Ordering::SeqCst);
    until(cx, "its answer", |_| {
        running.lab.reads.load(Ordering::SeqCst) > reads
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    until(cx, "what was written meanwhile", |_| {
        written(&running).len() == 3
    });
    assert_eq!(written(&running)[1..], ["Then the names", "And the tests"]);
    // The agent quits: its shell gets nothing, and the words are kept.
    running.lab.has_quit.store(true, Ordering::SeqCst);
    let frame = shell.read_with(cx, |s, cx| s.hub().read(cx).frame.clone());
    cx.simulate_input("rm the old ones");
    cx.simulate_keystrokes("enter");
    until(cx, "what became of it", |cx| {
        frame.read_with(cx, |f, _| f.status.is_some()) || written(&running).len() > 3
    });
    assert_eq!(written(&running).len(), 3, "typed into the shell");
    let said = frame.read_with(cx, |f, _| f.status.as_ref().unwrap().text.clone());
    assert_eq!(said, "seat-fmn_work did not get it: its agent has quit");
    running.lab.has_quit.store(false, Ordering::SeqCst);
    cx.simulate_keystrokes("enter");
    until(cx, "the words kept", |_| written(&running).len() == 4);
    assert_eq!(written(&running)[3], "rm the old ones");
    // One that may be there stays out of the field, where the next Enter
    // would send it along with what was written since.
    let status = |cx: &mut gpui::VisualTestContext| {
        frame.read_with(cx, |f, _| f.status.as_ref().map(|s| s.text.clone()))
    };
    let copied = |cx: &mut gpui::VisualTestContext| {
        click(cx, "status-other");
        cx.read_from_clipboard().and_then(|item| item.text())
    };
    let fails_unsent = |text: &str, cx: &mut gpui::VisualTestContext| {
        let before = written(&running).len();
        running.lab.withholds_enter.store(true, Ordering::SeqCst);
        running.lab.is_held.store(true, Ordering::SeqCst);
        cx.simulate_input(text);
        cx.simulate_keystrokes("enter");
        until(cx, "it on its way", |_| written(&running).len() > before);
        running.lab.withholds_enter.store(false, Ordering::SeqCst);
    };
    fails_unsent("First", cx);
    cx.simulate_input("Second");
    running.lab.is_held.store(false, Ordering::SeqCst);
    until(cx, "that it may be there", |cx| {
        status(cx).is_some_and(|said| said.contains("may have it"))
    });
    assert_eq!(copied(cx).as_deref(), Some("First"));
    // Sent again on purpose, it is refused over itself: it may still be there.
    click(cx, "run-seat-message-seat_work");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("First");
    cx.simulate_keystrokes("enter");
    until(cx, "that it may be this one that stands there", |cx| {
        status(cx).is_some_and(|said| !said.contains("seat-fmn_work may have it:"))
    });
    assert!(status(cx).unwrap().contains("probably this one"));
    running.lab.draft.lock().unwrap().take();
    cx.simulate_input("Second");
    cx.simulate_keystrokes("enter");
    until(cx, "the second alone", |_| written(&running).len() == 6);
    assert_eq!(written(&running)[4..], ["First", "Second"]);
    // Neither one delivered nor another that may be there makes it forgotten.
    fails_unsent("Third", cx);
    running.lab.is_held.store(false, Ordering::SeqCst);
    until(cx, "that the third may be there", |cx| {
        status(cx).is_some_and(|said| said.contains("seat-fmn_work may have it:"))
    });
    running.lab.draft.lock().unwrap().take();
    running.lab.has_quit.store(true, Ordering::SeqCst);
    cx.simulate_input("First");
    cx.simulate_keystrokes("enter");
    until(cx, "what came of the first again", |cx| {
        status(cx).is_some_and(|said| said.contains("its agent has quit"))
    });
    let said = status(cx).unwrap();
    assert!(said.contains("may have it from before"), "{said}");
    assert_eq!(copied(cx).as_deref(), Some("First"));
    click(cx, "run-seat-message-seat_work");
    // One that fails once its panel has closed is kept within reach.
    running.lab.has_quit.store(true, Ordering::SeqCst);
    running.lab.is_held.store(true, Ordering::SeqCst);
    cx.simulate_input("Lost");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    until(cx, "the panel closed", |cx| {
        cx.simulate_keystrokes("escape");
        cx.debug_bounds("card-panel").is_none()
    });
    running.lab.is_held.store(false, Ordering::SeqCst);
    until(cx, "that it did not get there", |cx| {
        status(cx).is_some_and(|said| said.contains("did not get it: its agent has quit"))
    });
    assert_eq!(copied(cx).as_deref(), Some("Lost"));
    running.lab.has_quit.store(false, Ordering::SeqCst);
    click(cx, "relay-card-fmn_work");
    until(cx, "the step's card for its panel", |cx| {
        cx.debug_bounds("run-details-open").is_some()
    });
    click(cx, "run-details-open");
    until(cx, "the panel once more", |cx| {
        cx.debug_bounds("run-seat-open-seat_work").is_some()
    });
    click(cx, "run-seat-open-seat_work");
    until(cx, "the session shown", |_| {
        !opened.0.lock().unwrap().is_empty()
    });
    assert_eq!(
        opened.0.lock().unwrap().last().unwrap(),
        &Ask::Reveal {
            what: "session".into(),
            id: running.session.clone(),
            node: Some(NodeId(running.node.clone())),
            part: None,
            beside: true,
        }
    );
    // Back on the run's board, the step opens its panel again.
    shell.update(cx, |shell, cx| {
        Host::new(shell.hub())
            .for_page("test", &[])
            .ask(
                Ask::Reveal {
                    what: "run".into(),
                    id: running.run.clone(),
                    node: Some(NodeId(running.node.clone())),
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap()
    });
    until(cx, "the run's view again", |cx| {
        cx.debug_bounds("run-graph").is_some()
    });
    click(cx, "run-graph");
    until(cx, "the board again", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    click(cx, "relay-card-fmn_work");
    until(cx, "the step's card again", |cx| {
        cx.debug_bounds("run-details-open").is_some()
    });
    click(cx, "run-details-open");
    until(cx, "the step's panel again", |cx| {
        cx.debug_bounds("run-seat-seat_work").is_some()
    });
    // While the Sessions page hears the session writing, its screen is
    // read again and again; once it is quiet, no more.
    let hears = |active: bool, cx: &mut gpui::VisualTestContext| {
        let session = Session {
            node: running.node.clone(),
            id: running.session.clone(),
            name: "seat-fmn_work".into(),
            active: Some(active),
            ..Default::default()
        };
        shell.update(cx, |shell, cx| {
            Host::new(shell.hub())
                .for_page("test-sessions", &[])
                .publish(
                    SessionList {
                        sessions: vec![session],
                        focused: None,
                    },
                    cx,
                )
                .unwrap()
        });
    };
    let before = running.lab.reads.load(Ordering::SeqCst);
    hears(true, cx);
    until(cx, "the screen read while it writes", |cx| {
        cx.executor().advance_clock(Duration::from_secs(2));
        running.lab.reads.load(Ordering::SeqCst) >= before + 3
    });
    hears(false, cx);
    // A read asked for before that is counted by the node when it gets there.
    // One on a timer would go on for as long as the clock does.
    let (mut reads, mut still) = (0, 0);
    until(cx, "a quiet session's screen read no more", |cx| {
        cx.executor().advance_clock(Duration::from_secs(2));
        let now = running.lab.reads.load(Ordering::SeqCst);
        still = if now == reads { still + 1 } else { 0 };
        reads = now;
        still >= 20
    });
    // Once the seat's session closes, nothing is followed and nothing can
    // be written to it. What went back in the field just before is not lost.
    running.lab.has_quit.store(true, Ordering::SeqCst);
    let said_at = |cx: &mut gpui::VisualTestContext| {
        frame.read_with(cx, |f, _| f.status.as_ref().map(|s| s.at))
    };
    let before = said_at(cx);
    click(cx, "run-seat-message-seat_work");
    cx.simulate_input("Last words");
    cx.simulate_keystrokes("enter");
    until(cx, "that they did not get there", |cx| {
        said_at(cx) != before
    });
    running.release.take().unwrap().send(()).unwrap();
    until(cx, "the seat closed", |cx| {
        cx.debug_bounds("run-seat-screen-seat_work").is_none()
            && cx.debug_bounds("run-seat-seat_work").is_some()
    });
    assert!(cx.debug_bounds("run-seat-send-seat_work").is_none());
    assert!(drawn(cx).is_empty(), "no session's screen is drawn now");
    assert!(status(cx).unwrap().contains("did not get it"));
    assert_eq!(copied(cx).as_deref(), Some("Last words"));
}
