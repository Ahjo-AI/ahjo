//! The user's Machine and Processes journeys, with a fake process
//! manager and controlled readings.
use ahjo_testkit::app::{Served, Started, click, serve, until};
use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use ahjo_app_kit::{Ask, Host, link::client::LinkState};
use ahjo_host_contract::{
    self as wire, Facts, Gpu, Heavy, Outcome, Point, Process, ProcessKind, ProcessManager,
    ProcessState, Reading, ReadingFrame, State, Usage,
    commands::{
        ProcessActed, ProcessList, ProcessRestart, ProcessStart, ProcessStop, ProcessesListed,
    },
};
use ahjo_node_kit::{Area, BoxFuture, Built, Channel, Client, Command, Effect, Listing, Setup};
use ahjo_testkit::node::Node;
use gpui::{Modifiers, TestAppContext, VisualTestContext};
use tokio::sync::mpsc::{self as tokio_mpsc, UnboundedReceiver, UnboundedSender};

#[derive(Default)]
struct Control {
    on: AtomicBool,
    /// The processes stop reading.
    unread: AtomicBool,
    forwards: AtomicUsize,
    restarts: AtomicUsize,
    /// Each action asked, as `verb id`, in order.
    acted: Mutex<Vec<String>>,
    // One app socket: the test owns the sender and its channel takes the receiver.
    sender: Mutex<Option<UnboundedSender<Vec<u8>>>>,
    receiver: Mutex<Option<UnboundedReceiver<Vec<u8>>>>,
}
static CONTROL: OnceLock<Arc<Control>> = OnceLock::new();
const FAKE: Listing = Listing {
    name: "host",
    kinds: &[wire::HOST..=wire::HOST_EVENT],
    commands: &[
        "process_list",
        "process_start",
        "process_stop",
        "process_restart",
    ],
    build: &build,
};
fn build(setup: &Setup) -> anyhow::Result<Built> {
    Built::now(FakeArea(
        CONTROL.get().unwrap().clone(),
        setup.node.id.to_string(),
    ))
}

fn process(unit: &str, kind: ProcessKind, state: ProcessState, owner: Option<&str>) -> Process {
    Process {
        id: format!("user/{unit}"),
        manager: ProcessManager::User,
        unit: unit.into(),
        name: unit.rsplit_once('.').map_or(unit, |(n, _)| n).into(),
        kind,
        owner: owner.map(str::to_owned),
        description: format!("{unit} does its work"),
        state,
        sub: String::new(),
        result: String::new(),
        memory: None,
        starts: None,
        triggers: vec![],
        off: false,
        controllable: true,
        refusal: None,
        holds_sessions: false,
        holds_node: false,
        since: None,
        restarts: 0,
    }
}

/// The machine's processes: a web service and its broken sibling, a
/// sessions keeper, a nightly backup timer, one set up but off, the
/// system's ssh and a Windows task.
fn processes() -> Vec<Process> {
    use ProcessKind::*;
    use ProcessState::*;
    let mut web = process("web.service", Service, Running, Some("web"));
    web.memory = Some(184_000_000);
    let broken = process("broken.service", Service, Failed, Some("web"));
    let mut keeper = process("keeper.service", Service, Running, Some("host-setup"));
    keeper.holds_sessions = true;
    keeper.refusal = Some("It holds terminal sessions: stopping it would end them.".into());
    let mut backup = process("backup.timer", Timer, Waiting, Some("host-setup"));
    backup.starts = Some("backup.service".into());
    let mut idle = process("idle.service", Service, Stopped, Some("web"));
    idle.off = true;
    let mut ssh = process("ssh.service", Service, Running, Some("system"));
    ssh.id = "system/ssh.service".into();
    ssh.manager = ProcessManager::System;
    ssh.controllable = false;
    ssh.refusal = Some("The system's: this node's user does not start or stop it.".into());
    let mut task = process("Autostart", Windows, Recorded, Some("host-setup"));
    task.id = "windows/Autostart".into();
    task.manager = ProcessManager::Windows;
    task.name = "Autostart".into();
    task.controllable = false;
    task.triggers = vec!["at boot".into()];
    vec![web, broken, keeper, backup, idle, ssh, task]
}

struct FakeArea(Arc<Control>, String);
impl Area for FakeArea {
    fn commands(&self) -> Vec<Command> {
        let reading = self.0.clone();
        let list_node = self.1.clone();
        let acting = |verb: &'static str, control: Arc<Control>, node: String| {
            move |id: String| {
                control.acted.lock().unwrap().push(format!("{verb} {id}"));
                let node = node.clone();
                let control = control.clone();
                async move {
                    if verb == "restart" {
                        control.restarts.fetch_add(1, Ordering::SeqCst);
                        return Err(ahjo_core::Error::new(
                            "service_failed",
                            "Restart refused by fake manager",
                        ));
                    }
                    let mut process = processes().into_iter().find(|p| p.id == id).unwrap();
                    process.state = match verb {
                        "stop" => ProcessState::Stopped,
                        _ if process.kind == ProcessKind::Timer => ProcessState::Waiting,
                        _ => ProcessState::Running,
                    };
                    Ok(ProcessActed {
                        node,
                        process,
                        errors: vec![],
                        outcome: Outcome::Done,
                    })
                }
            }
        };
        let start = acting("start", self.0.clone(), self.1.clone());
        let stop = acting("stop", self.0.clone(), self.1.clone());
        let restart = acting("restart", self.0.clone(), self.1.clone());
        vec![
            Command::for_request::<ProcessList, _, _>(Effect::Reads, move |_| {
                let reading = reading.clone();
                let node = list_node.clone();
                async move {
                    if reading.unread.load(Ordering::SeqCst) {
                        return Err(ahjo_core::Error::new(
                            "unavailable",
                            "systemctl gave no answer",
                        ));
                    }
                    Ok(ProcessesListed {
                        node,
                        processes: processes(),
                        errors: vec![],
                    })
                }
            }),
            Command::for_request::<ProcessStart, _, _>(Effect::Sets, move |a| start(a.id)),
            Command::for_request::<ProcessStop, _, _>(Effect::Sets, move |a| stop(a.id)),
            Command::for_request::<ProcessRestart, _, _>(Effect::Writes, move |a| restart(a.id)),
        ]
    }
    fn channel(&self, _: Client) -> Option<Box<dyn Channel>> {
        let receiver = self
            .0
            .receiver
            .lock()
            .unwrap()
            .take()
            .expect("one app socket");
        Some(Box::new(FakeChannel {
            control: self.0.clone(),
            receiver,
            initial: None,
        }))
    }
}
struct FakeChannel {
    control: Arc<Control>,
    receiver: UnboundedReceiver<Vec<u8>>,
    initial: Option<Vec<u8>>,
}
impl Channel for FakeChannel {
    fn receive(&mut self, frame: Vec<u8>) -> BoxFuture<'_, ()> {
        Box::pin(async move {
            if let [wire::HOST, on] = frame.as_slice() {
                self.control.on.store(*on != 0, Ordering::SeqCst);
                self.initial = (*on != 0).then(snapshot);
            }
        })
    }
    fn next(&mut self) -> BoxFuture<'_, Option<Vec<u8>>> {
        Box::pin(async move {
            if let Some(frame) = self.initial.take() {
                return Some(frame);
            }
            loop {
                let frame = self.receiver.recv().await?;
                if self.control.on.load(Ordering::SeqCst) {
                    self.control.forwards.fetch_add(1, Ordering::SeqCst);
                    return Some(frame);
                }
            }
        })
    }
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}
fn sample(cpu: f32) -> ReadingFrame {
    let reading = Reading {
        at: now(),
        cpu: Some(cpu),
        memory: Some(Usage { used: 2, total: 4 }),
        swap: Some(Usage { used: 1, total: 4 }),
        swap_activity_bps: Some(2_000_000.),
        gpu_reason: Some("nvidia-smi failed".into()),
        heavy: Some(vec![Heavy {
            name: "rustc".into(),
            cwd: Some("/srv/fixture".into()),
            pids: vec![1, 2],
            cpu: Some(40.),
            memory: 1 << 30,
        }]),
        ..Reading::default()
    };
    ReadingFrame {
        point: Point::of(&reading),
        reading,
    }
}
fn frame(kind: u8, body: &impl serde::Serialize) -> Vec<u8> {
    let mut data = vec![kind];
    data.extend(serde_json::to_vec(body).unwrap());
    data
}
fn snapshot() -> Vec<u8> {
    let reading = sample(10.0);
    frame(
        wire::HOST_STATE,
        &State {
            facts: Facts {
                threads: 4,
                ..Facts::default()
            },
            minutes: vec![reading.point],
            latest: Some(reading.reading),
            ..State::default()
        },
    )
}
struct Fixture {
    control: Arc<Control>,
}
fn start() -> Served<Fixture> {
    let control = Arc::new(Control::default());
    let (tx, rx) = tokio_mpsc::unbounded_channel();
    *control.sender.lock().unwrap() = Some(tx);
    *control.receiver.lock().unwrap() = Some(rx);
    assert!(CONTROL.set(control.clone()).is_ok());
    serve(move || async move {
        let node = Node::start(&[FAKE], "").await.unwrap();
        Started::new(node, Fixture { control })
    })
}
fn selector(s: String) -> &'static str {
    Box::leak(s.into_boxed_str())
}
#[gpui::test]
fn host_journeys(cx: &mut TestAppContext) {
    let running = start();
    let dir = ahjo_testkit::fresh_dir("ahjo-host-journey");
    cx.executor().allow_parking();
    cx.update(ahjo_app_shell::prepare);
    let (url, settings) = (running.url.clone(), dir.join("app.json"));
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_host_app::build, ahjo_host_app::build_processes],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    let node = running.id.clone();
    let at = |what: String| selector(what);
    let shows = |cx: &mut VisualTestContext, s: &'static str| cx.debug_bounds(s).is_some();
    until(cx, "the node link", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    until(cx, "initial host subscription", |_| {
        running.control.on.load(Ordering::SeqCst)
    });

    // Is this machine all right: the list says how much is wrong, the
    // machine names each trouble, and every figure reads now. Its
    // processes are the Processes page's, not the machine's verdict.
    let verdict = at(format!("host-verdict-{node}-1 to look at"));
    until(cx, "the verdict", |cx| shows(cx, verdict));
    for figure in ["cpu-10%", "memory-50%"] {
        let legend = at(format!("host-legend-{figure}"));
        until(cx, figure, |cx| shows(cx, legend));
    }
    assert!(!shows(cx, "host-legend-gpu-0%"), "no GPU was read");
    let swapping = "host-trouble-Swapping 1.9 MiB/s: memory is short";
    until(cx, "swap churn", |cx| shows(cx, swapping));
    until(cx, "what is heavy", |cx| shows(cx, "host-heavy-rustc ×2"));

    // A reading as it comes.
    let mut gpu_sample = sample(31.0);
    gpu_sample.reading.gpu_reason = None;
    gpu_sample.reading.gpus.push(Gpu {
        name: "NVIDIA GeForce RTX 4070 Ti SUPER fixture".into(),
        util: Some(35.),
        ..Gpu::default()
    });
    gpu_sample.point = Point::of(&gpu_sample.reading);
    let send = |f: Vec<u8>| {
        running
            .control
            .sender
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .send(f)
            .unwrap()
    };
    send(frame(wire::HOST_READING, &gpu_sample));
    until(cx, "the pushed reading", |cx| {
        shows(cx, "host-legend-cpu-31%")
    });
    until(cx, "the GPU reading", |cx| shows(cx, "host-legend-gpu-35%"));
    assert_eq!(running.control.forwards.load(Ordering::SeqCst), 1);

    // Wide, each figure stands beside the chart; in a narrow window the
    // figures stand above it and the chart takes the whole width.
    let beside = |cx: &mut VisualTestContext| {
        let legend = cx.debug_bounds("host-legend-cpu-31%");
        let chart = cx.debug_bounds("host-chart");
        legend.zip(chart).map(|(l, c)| l.right() <= c.left())
    };
    cx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1000.)));
    until(cx, "the figures beside the chart", |cx| {
        beside(cx) == Some(true)
    });
    cx.simulate_resize(gpui::size(gpui::px(640.), gpui::px(900.)));
    until(cx, "the figures above the chart", |cx| {
        let legend = cx.debug_bounds("host-legend-cpu-31%");
        let chart = cx.debug_bounds("host-chart");
        legend
            .zip(chart)
            .is_some_and(|(l, c)| l.bottom() <= c.top() && l.left() <= c.left())
    });
    cx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1000.)));
    until(cx, "the figures beside the chart again", |cx| {
        beside(cx) == Some(true)
    });

    // The mouse over the figures reads one moment in all of them.
    let chart = cx.debug_bounds("host-chart").expect("the figures");
    let legend = cx.debug_bounds("host-legend-gpu-35%").expect("GPU legend");
    assert!(
        legend.size.width > gpui::px(210.),
        "use available width for the device name"
    );
    let pointer = chart.center();
    cx.simulate_mouse_move(pointer, None, Modifiers::none());
    until(cx, "the moment under the mouse", |cx| {
        shows(cx, "host-hover")
    });
    let hovered_chart = cx.debug_bounds("host-chart").expect("the figures");
    assert_eq!(hovered_chart, chart, "hover does not move the time axis");
    let label = cx.debug_bounds("host-hover").expect("the hovered time");
    assert!(
        (f32::from(label.center().x - pointer.x)).abs() < 2.0,
        "the hovered time stays under the pointer"
    );
    cx.simulate_mouse_move(
        gpui::point(gpui::px(10.), gpui::px(10.)),
        None,
        Modifiers::none(),
    );
    until(cx, "live figures return after leaving the chart", |cx| {
        !shows(cx, "host-hover") && shows(cx, "host-legend-cpu-31%")
    });

    // Processes: each owner's card, what failed first, and how many run
    // and failed in the head.
    click(cx, "tab-processes");
    let row = |id: &str| at(format!("process-row-{node}-{id}"));
    until(cx, "the processes", |cx| {
        shows(cx, "processes-counts-3 running · 1 failed") && shows(cx, row("user/web.service"))
    });
    for card in ["web", "host-setup", "System"] {
        assert!(shows(cx, at(format!("processes-card-{card}"))), "{card}");
    }
    let broken = cx.debug_bounds(row("user/broken.service")).unwrap();
    let web = cx.debug_bounds(row("user/web.service")).unwrap();
    assert!(broken.top() < web.top(), "failing first in its card");
    assert!(shows(
        cx,
        at(format!("process-state-{node}-user/broken.service-failed"))
    ));
    assert!(shows(
        cx,
        at(format!("process-state-{node}-windows/Autostart-at boot"))
    ));
    // What is set up but off waits folded.
    assert!(!shows(cx, row("user/idle.service")));
    let fold = at(format!("processes-fold-{node}-owner-web"));
    click(cx, fold);
    until(cx, "the unfolded off service", |cx| {
        shows(cx, row("user/idle.service"))
    });
    click(cx, fold);
    until(cx, "folded again", |cx| {
        !shows(cx, row("user/idle.service"))
    });

    // A refused restart stays on its row in the manager's words.
    click(cx, row("user/web.service"));
    until(cx, "the web service's menu", |cx| {
        shows(cx, "menu-label-Restart")
    });
    click(cx, "menu-label-Restart");
    let said = at(format!("process-said-{node}-user/web.service"));
    until(cx, "the refusal on its row", |cx| shows(cx, said));
    assert_eq!(running.control.restarts.load(Ordering::SeqCst), 1);
    running.control.acted.lock().unwrap().clear();
    // A running service's menu: Restart, and Stop asked before it runs.
    click(cx, row("user/web.service"));
    until(cx, "the web service's menu", |cx| {
        shows(cx, "menu-label-Restart") && shows(cx, "menu-label-Stop")
    });
    assert!(!shows(cx, "menu-label-Start"));
    click(cx, "menu-label-Stop");
    assert!(
        running.control.acted.lock().unwrap().is_empty(),
        "the first press only arms the stop"
    );
    click(cx, "menu-label-Stop");
    until(cx, "the web service stopped", |cx| {
        shows(
            cx,
            at(format!("process-state-{node}-user/web.service-stopped")),
        )
    });
    assert_eq!(
        *running.control.acted.lock().unwrap(),
        ["stop user/web.service"]
    );
    // A failed service starts.
    click(cx, row("user/broken.service"));
    until(cx, "the broken service's menu", |cx| {
        shows(cx, "menu-label-Start")
    });
    cx.simulate_keystrokes("escape");
    until(cx, "the menu closed", |cx| !shows(cx, "menu-label-Start"));
    click(cx, row("user/keeper.service"));
    // The keeper of sessions offers no stop or restart: the stop says why.
    until(cx, "the keeper's menu", |cx| shows(cx, "menu-label-Stop"));
    assert!(!shows(cx, "menu-label-Restart"));
    click(cx, "menu-label-Stop");
    click(cx, "menu-label-Stop");
    cx.simulate_keystrokes("escape");
    assert!(
        !running
            .control
            .acted
            .lock()
            .unwrap()
            .iter()
            .any(|a| a.contains("keeper")),
        "a session keeper is never stopped"
    );
    // A timer runs its job now.
    click(cx, row("user/backup.timer"));
    until(cx, "the timer's menu", |cx| shows(cx, "menu-label-Run now"));
    click(cx, "menu-label-Run now");
    until(cx, "the timer ran", |_| {
        running
            .control
            .acted
            .lock()
            .unwrap()
            .contains(&"start user/backup.timer".to_owned())
    });
    // The system's and the Windows side's offer nothing to press.
    click(cx, row("system/ssh.service"));
    until(cx, "the system's menu", |cx| {
        shows(cx, "menu-label-Copy id")
    });
    for verb in ["Start", "Stop", "Restart"] {
        assert!(!shows(cx, at(format!("menu-label-{verb}"))), "{verb}");
    }
    cx.simulate_keystrokes("escape");

    // Operations reveals a timer's service: its timer's row, chosen.
    let node_id = shell.read_with(cx, |s, cx| s.hub().read(cx).live_nodes()[0].id.clone());
    let operations = shell.read_with(cx, |s, _| Host::new(s.hub()).for_page("scheduled", &[]));
    let ask = Ask::Reveal {
        what: "service".into(),
        id: "idle.service".into(),
        node: Some(node_id),
        part: None,
        beside: false,
    };
    cx.update(|_, cx| operations.ask(ask, cx)).unwrap();
    until(cx, "the revealed off service, unfolded", |cx| {
        shows(cx, row("user/idle.service"))
    });
    // The keys move along the rows and open the chosen row's menu.
    cx.simulate_keystrokes("enter");
    until(cx, "the menu of the revealed row", |cx| {
        shows(cx, "menu-label-Start")
    });
    cx.simulate_keystrokes("escape");

    // Processes that could not be read say why.
    running.control.unread.store(true, Ordering::SeqCst);
    click(cx, "processes-refresh");
    until(cx, "the unread processes", |cx| {
        shows(cx, "processes-unread")
    });
    let _ = std::fs::remove_dir_all(dir);
}
