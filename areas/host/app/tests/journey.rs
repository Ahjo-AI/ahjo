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
        LoadShow, LoadShown, ProcessActed, ProcessList, ProcessRestart, ProcessStart, ProcessStop,
        ProcessesListed,
    },
    heavy::{HeavyHour, HeavyShow, HeavyShown, HeavyTally},
    record::{HOURS_VERSION, HourLoad, LoadGroup, LoadUse, MinuteLoad},
    software::{
        AptUpdate, AptUpdates, BootCheck, BrewOutdated, NpmBehind, Probed, SoftwarePath,
        SoftwareShow, SoftwareShown, SoftwareTool, SoftwareToolKind, Ubuntu,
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
    /// The state each action left its process in, which the list then
    /// gives as a manager would: a list the app asks for after an action
    /// never undoes it.
    left: Mutex<std::collections::HashMap<String, ProcessState>>,
    /// The hours asked for minute by minute.
    opened: Mutex<Vec<u64>>,
    /// The software readings taken anew, as `fresh` asks. Until one is,
    /// the node keeps the reading that failed and answers with it.
    software_read: AtomicUsize,
    // One app socket: the test owns the sender and its channel takes the receiver.
    sender: Mutex<Option<UnboundedSender<Vec<u8>>>>,
    receiver: Mutex<Option<UnboundedReceiver<Vec<u8>>>>,
}
static CONTROL: OnceLock<Arc<Control>> = OnceLock::new();
const FAKE: Listing = Listing {
    name: "host",
    kinds: &[wire::HOST..=wire::HOST_EVENT],
    commands: &[
        "heavy_show",
        "load_show",
        "process_list",
        "process_start",
        "process_stop",
        "process_restart",
        "software_show",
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
                    control
                        .left
                        .lock()
                        .unwrap()
                        .insert(id.clone(), process.state);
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
        let load_node = self.1.clone();
        let software_node = self.1.clone();
        let heavy_node = self.1.clone();
        let software_asked = self.0.clone();
        let opened = self.0.clone();
        vec![
            Command::for_request::<LoadShow, _, _>(Effect::Reads, move |args| {
                let node = load_node.clone();
                if let Some(hour) = args.hour {
                    opened.opened.lock().unwrap().push(hour);
                }
                async move { Ok(load(node, args.hour)) }
            }),
            Command::for_request::<HeavyShow, _, _>(Effect::Reads, move |_| {
                let node = heavy_node.clone();
                async move { Ok(heavy(node)) }
            }),
            Command::for_request::<SoftwareShow, _, _>(Effect::Reads, move |args| {
                let node = software_node.clone();
                let read = &software_asked.software_read;
                let taken = match args.fresh {
                    Some(true) => read.fetch_add(1, Ordering::SeqCst) + 1,
                    _ => read.load(Ordering::SeqCst),
                };
                async move {
                    let mut shown = match taken {
                        0 => {
                            return Err(ahjo_core::Error::new("unavailable", "apt gave no answer"));
                        }
                        _ => software(node),
                    };
                    if args.fresh == Some(true) && taken > 1 {
                        shown.fresh_refused = Some("one was taken less than a minute ago".into());
                    }
                    Ok(shown)
                }
            }),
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
                    let left = reading.left.lock().unwrap().clone();
                    let mut processes = processes();
                    for p in &mut processes {
                        if let Some(state) = left.get(&p.id) {
                            p.state = *state;
                        }
                    }
                    Ok(ProcessesListed {
                        node,
                        processes,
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
        disks: vec![wire::Disk {
            name: "/".into(),
            mount: "/".into(),
            used: 52 << 30,
            total: 100 << 30,
        }],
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
        load: Some(12.),
        uptime: Some(90_061),
        windows_memory: Some(Usage { used: 3, total: 4 }),
        windows_held_for_linux: Some(2),
        ..Reading::default()
    };
    ReadingFrame {
        point: Point::of(&reading),
        reading,
    }
}
/// A software reading: a boot check finding, Ubuntu a package behind
/// for security, one harness.
/// heavy's jobs: one running, one waiting long, and a week with a job
/// stopped for memory two days back.
fn heavy(node: String) -> HeavyShown {
    let now = now();
    HeavyShown {
        node,
        now,
        waiting: 1,
        waiting_longest_ms: Some(15 * 60_000),
        running: 1,
        day: HeavyTally {
            done: 2,
            ..HeavyTally::default()
        },
        week: HeavyTally {
            done: 2,
            failed: 0,
            stopped_for_memory: 1,
            end_not_read: 0,
            longest_wait_ms: Some(15 * 60_000),
        },
        hours: vec![HeavyHour {
            hour: (now - 2 * 24 * HOUR) / HOUR * HOUR,
            tally: HeavyTally {
                stopped_for_memory: 1,
                end_not_read: 0,
                longest_wait_ms: Some(30_000),
                ..HeavyTally::default()
            },
        }],
        waits_from: None,
        ends_from: None,
        not_read: None,
    }
}

fn software(node: String) -> SoftwareShown {
    SoftwareShown {
        node,
        read_at: now(),
        age_seconds: 0,
        fresh_refused: None,
        is_reading_again: false,
        path: SoftwarePath::default(),
        ubuntu: Ubuntu {
            kernel: Some("6.18.58.1".into()),
            is_restart_needed: false,
            restart_for: vec![],
            updates: Probed::Read(AptUpdates {
                security: 1,
                packages: vec![AptUpdate {
                    package: "openssl".into(),
                    installed: "3.0.1".into(),
                    available: "3.0.2".into(),
                    is_security: true,
                }],
            }),
        },
        homebrew: Probed::Read(BrewOutdated::default()),
        npm: Probed::Read(NpmBehind::default()),
        tools: vec![SoftwareTool {
            name: "claude".into(),
            kind: SoftwareToolKind::Harness,
            path: Some("/usr/local/bin/claude".into()),
            version: Some("2.1.352".into()),
            not_read: None,
        }],
        shadowed: vec![],
        not_compared: vec![],
        boot_check: Probed::Read(BootCheck {
            checked_at: now(),
            findings: vec!["file skills (link): /home/u/.skills differs from /srv/skills".into()],
            says: vec!["Skills link differs".into()],
        }),
    }
}
const HOUR: u64 = 3_600_000;
/// A day and a half of hours to now, the agents' harnesses busy in each,
/// processes killed for memory in this hour; and an hour asked for
/// minute by minute.
fn load(node: String, hour: Option<u64>) -> LoadShown {
    let current = now() / HOUR * HOUR;
    let hours = (0..36)
        .rev()
        .map(|back| {
            let at = current - back * HOUR;
            HourLoad {
                v: HOURS_VERSION,
                hour: at,
                minutes: 60,
                processor_peak: Some(40.),
                processor: Some(20.),
                linux_peak: Some(16_000_000_000),
                linux: Some(12_000_000_000),
                linux_total: Some(31_000_000_000),
                linux_file_cache: Some(15_000_000_000),
                windows_peak: Some(50_000_000_000),
                windows: Some(40_000_000_000),
                windows_total: Some(62_000_000_000),
                graphics_peak: Some(5.),
                graphics: Some(1.),
                waiting_peak: Some(2.),
                oom_kills: if back == 0 { 148 } else { 0 },
                uses: vec![
                    LoadUse {
                        group: LoadGroup::AgentHarnesses,
                        name: "Claude Code".into(),
                        processor: 12.,
                        memory: 6_000_000_000,
                    },
                    LoadUse {
                        group: LoadGroup::AgentHarnesses,
                        name: "Codex".into(),
                        processor: 4.,
                        memory: 2_000_000_000,
                    },
                    LoadUse {
                        group: LoadGroup::System,
                        name: "system".into(),
                        processor: 4.,
                        memory: 4_000_000_000,
                    },
                ],
            }
        })
        .collect();
    let minutes = hour.map(|h| {
        (0..60)
            .map(|m| MinuteLoad {
                t: h + m * 60_000,
                processor: Some(20.),
                linux: Some(12_000_000_000),
                linux_file_cache: Some(15_000_000_000),
                windows: None,
                graphics: None,
                waiting: None,
                oom_kills: 0,
                processor_by: [16., 0., 0., 0., 4.],
                memory_by: [8_000_000_000, 0, 0, 0, 4_000_000_000],
            })
            .collect()
    });
    LoadShown {
        node,
        from: current - 35 * HOUR,
        until: current + HOUR,
        threads: 24,
        hours,
        recorded_from: Some(current - 35 * HOUR),
        restarts: vec![current - 2 * HOUR + 60_000],
        restarts_unread: None,
        up: vec![],
        heavy_unnamed: None,
        hours_held: None,
        minutes,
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

    // What this machine is doing now, on dials: the one in trouble says so
    // in its own place, and the uptime counts. With one node there is
    // nothing to choose: no list, no options.
    until(cx, "the memory dial, swapping", |cx| {
        shows(cx, "now-memory-50%-failing")
    });
    assert!(!shows(cx, "host-nodes"), "one node, nothing to choose");
    assert!(shows(cx, "now-windows-75%"));
    assert!(shows(cx, "now-windows-parts"));
    assert!(shows(cx, "now-load-12.0"));
    // The state's reading may be a minute old, so it tells no uptime.
    assert!(!shows(cx, "now-uptime"));
    until(cx, "what is heavy", |cx| shows(cx, "host-heavy-rustc ×2"));

    // A reading as it comes.
    let mut gpu_sample = sample(31.0);
    gpu_sample.reading.gpu_reason = None;
    // A node that cannot tell Windows' parts apart shows the dial whole.
    gpu_sample.reading.windows_held_for_linux = None;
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
    until(cx, "the pushed reading", |_| {
        running.control.forwards.load(Ordering::SeqCst) == 1
    });
    until(cx, "Windows' memory whole", |cx| {
        !shows(cx, "now-windows-parts")
    });
    assert!(shows(cx, "now-windows-75%"));
    cx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1200.)));

    // The load: the last day as two graphs, who used it by group, and
    // eight days of hours as squares.
    until(cx, "the load", |cx| {
        shows(cx, "chart-load-processor") && shows(cx, "chart-load-grid-processor")
    });
    for grid in ["linux", "windows", "graphics", "waiting"] {
        assert!(shows(cx, at(format!("chart-load-grid-{grid}"))), "{grid}");
    }
    assert!(shows(cx, "chart-load-memory"));
    until(cx, "the uptime", |cx| shows(cx, "now-uptime"));
    // Pointing at a group shows its split by name.
    let group = cx
        .debug_bounds("legend-Agent harnesses")
        .expect("the legend");
    cx.simulate_mouse_move(group.center(), None, Modifiers::none());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    until(cx, "the agents' split", |cx| shows(cx, "load-split"));
    cx.simulate_mouse_move(
        gpui::point(gpui::px(5.), gpui::px(5.)),
        None,
        Modifiers::none(),
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    until(cx, "the split put away", |cx| !shows(cx, "load-split"));
    // Pointing at a dial opens what is behind it, and a press keeps it.
    let away = gpui::point(gpui::px(5.), gpui::px(5.));
    let rest = |cx: &mut VisualTestContext, at: gpui::Point<gpui::Pixels>| {
        cx.simulate_mouse_move(at, None, Modifiers::none());
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(300));
    };
    let memory = cx.debug_bounds("now-memory-50%-failing").expect("the dial");
    let load_at = cx.debug_bounds("load").expect("the load");
    rest(cx, memory.center());
    until(cx, "the dial's card", |cx| shows(cx, "now-card-memory"));
    cx.simulate_click(memory.center(), Modifiers::none());
    rest(cx, away);
    until(cx, "the card kept", |cx| shows(cx, "now-card-memory"));
    cx.simulate_keystrokes("escape");
    until(cx, "the card put away", |cx| !shows(cx, "now-card-memory"));
    // A press before its card has opened keeps it too.
    cx.simulate_click(memory.center(), Modifiers::none());
    until(cx, "the card at once", |cx| shows(cx, "now-card-memory"));
    rest(cx, away);
    assert!(shows(cx, "now-card-memory"), "kept with the pointer gone");
    cx.simulate_keystrokes("escape");
    until(cx, "it put away", |cx| !shows(cx, "now-card-memory"));
    // The trouble gone, nothing has moved.
    let mut well = gpu_sample.clone();
    well.reading.at = now();
    well.reading.swap_activity_bps = Some(0.);
    send(frame(wire::HOST_READING, &well));
    until(cx, "the memory dial, well", |cx| {
        shows(cx, "now-memory-50%")
    });
    assert_eq!(cx.debug_bounds("load"), Some(load_at), "nothing moved");
    assert_eq!(cx.debug_bounds("now-memory-50%"), Some(memory));
    // The squares' key is behind the (i).
    let info = cx.debug_bounds("info-load-key").expect("the (i)");
    rest(cx, info.center());
    until(cx, "the key", |cx| shows(cx, "load-key"));
    rest(cx, away);
    until(cx, "the key put away", |cx| !shows(cx, "load-key"));
    // Pointing at a graph reads that hour, and opens its card; pressing
    // opens it minute by minute.
    let graph = cx.debug_bounds("chart-load-processor").expect("the graph");
    cx.simulate_mouse_move(graph.center(), None, Modifiers::none());
    until(cx, "the hour under the pointer", |cx| {
        shows(cx, "load-readout")
    });
    rest(cx, graph.center());
    until(cx, "the graph's hour", |cx| shows(cx, "load-hour"));
    cx.simulate_click(graph.center(), Modifiers::none());
    until(cx, "the graph's hour, opened", |cx| {
        shows(cx, "chart-load-minutes-processor")
    });
    assert_eq!(running.control.opened.lock().unwrap().drain(..).count(), 1);
    cx.simulate_keystrokes("escape");
    until(cx, "it put away", |cx| !shows(cx, "load-minutes"));
    rest(cx, away);
    // This hour's square, today's last row: pointing shows the hour,
    // pressing opens it minute by minute.
    let grid = cx
        .debug_bounds("chart-load-grid-processor")
        .expect("the squares");
    let local = f32::from(jiff::Zoned::now().hour());
    let cell_w = (f32::from(grid.size.width) - 52. - 23. * 2.) / 24.;
    let square = gpui::point(
        grid.left() + gpui::px(52. + local * (cell_w + 2.) + cell_w / 2.),
        grid.top() + gpui::px(16. + 7. * 18. + 8.),
    );
    cx.simulate_mouse_move(square, None, Modifiers::none());
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    until(cx, "the hour's card", |cx| shows(cx, "load-hour"));
    cx.simulate_click(square, Modifiers::none());
    until(cx, "the hour minute by minute", |cx| {
        shows(cx, "load-minutes") && shows(cx, "chart-load-minutes-processor")
    });
    let current = now() / HOUR * HOUR;
    assert_eq!(*running.control.opened.lock().unwrap(), [current]);
    cx.simulate_keystrokes("escape");
    until(cx, "the hour put away", |cx| !shows(cx, "load-minutes"));

    // Beside the load, a column of the other parts, each a few lines:
    // pressing one opens it in full beside it. The first software reading
    // fails, and the entry says so.
    let line = |words: &str| selector(format!("machine-line-Software-{words}"));
    until(cx, "the software not read", |cx| {
        shows(cx, line("Not read: apt gave no answer"))
    });
    let column = cx.debug_bounds("machine-column").expect("the column");
    let load = cx.debug_bounds("load").expect("the load");
    assert!(
        column.left() >= load.right(),
        "the column stands beside the load"
    );
    assert!(column.top() <= load.top(), "at the load's top");
    assert!(shows(cx, "machine-entry-Disks"));
    assert!(shows(cx, "machine-line-Disks-/ 52% full, 48 GB free"));
    // The hour's card put away first: the pointer leaves the squares.
    cx.simulate_mouse_move(
        gpui::point(gpui::px(5.), gpui::px(5.)),
        None,
        Modifiers::none(),
    );
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    until(cx, "the hour's card put away", |cx| !shows(cx, "load-hour"));
    // Each entry opens its card beside the column, to its left and level
    // with the entry, which the kit outlines while the card is open.
    let beside = |cx: &mut VisualTestContext, card: &'static str, entry: &'static str| {
        let card = cx.debug_bounds(card).expect("the card");
        let entry = cx.debug_bounds(entry).expect("the entry");
        let outline = cx.debug_bounds("popup-origin").expect("the entry outlined");
        // Measured inside the entry's border.
        let near = |a: gpui::Pixels, b: gpui::Pixels| (a - b).abs() <= gpui::px(2.);
        assert!(
            near(outline.left(), entry.left()) && near(outline.top(), entry.top()),
            "the entry outlined: {outline:?}, {entry:?}"
        );
        assert!(card.right() <= entry.left(), "{card:?} left of {entry:?}");
        assert!(
            (card.top() - entry.top()).abs() < gpui::px(40.),
            "{card:?} level with {entry:?}"
        );
    };
    click(cx, "machine-entry-Software");
    until(cx, "the software card, not read", |cx| {
        shows(cx, "machine-software-card")
    });
    beside(cx, "machine-software-card", "machine-entry-Software");
    // Read again from the card: now it reads, and the entry has its lines.
    click(cx, "machine-software-again");
    until(cx, "the software's lines", |cx| {
        shows(cx, line("Skills link differs"))
            && shows(cx, line("1 Ubuntu behind, 1 for security"))
            && shows(cx, line("claude 2.1.352"))
    });
    assert!(!shows(cx, line("Nothing behind")), "one is behind");
    // The column says what is wrong; the card also has its path.
    assert!(shows(cx, "machine-software-boot-Skills link differs"));
    assert!(!shows(cx, "machine-software-refused"));
    // Again at once: the node declines, and the card says why.
    click(cx, "machine-software-again");
    until(cx, "the node's refusal", |cx| {
        shows(cx, "machine-software-refused")
    });
    cx.simulate_keystrokes("escape");
    until(cx, "the software put away", |cx| {
        !shows(cx, "machine-software-card")
    });
    // heavy's jobs: counts now, the day and the week, and the week day by
    // day in its card.
    let heavy_line = |words: &str| selector(format!("machine-line-Heavy jobs-{words}"));
    until(cx, "heavy's jobs", |cx| {
        shows(cx, heavy_line("1 running, 1 waiting up to 15 min"))
            && shows(cx, heavy_line("24 h: 2 done"))
            && shows(cx, heavy_line("7 days: 2 done, 1 stopped for memory"))
            && shows(cx, heavy_line("Longest wait this week 15 min"))
    });
    click(cx, "machine-entry-Heavy jobs");
    until(cx, "the week day by day", |cx| {
        shows(cx, "machine-heavy-card")
    });
    beside(cx, "machine-heavy-card", "machine-entry-Heavy jobs");
    {
        let zone = jiff::tz::TimeZone::system();
        let at = jiff::Timestamp::from_millisecond((now() - 2 * 24 * HOUR) as i64)
            .unwrap()
            .to_zoned(zone);
        let day = format!("{} {}", &format!("{:?}", at.weekday())[..3], at.day());
        let row = selector(format!("machine-heavy-day-{day}-0-0-1"));
        assert!(shows(cx, row), "{row}");
    }
    cx.simulate_keystrokes("escape");
    until(cx, "heavy's card put away", |cx| {
        !shows(cx, "machine-heavy-card")
    });

    click(cx, "machine-entry-Disks");
    until(cx, "the disks in full", |cx| {
        shows(cx, "machine-disks-card") && shows(cx, "host-disk-/-52%")
    });
    beside(cx, "machine-disks-card", "machine-entry-Disks");
    cx.simulate_keystrokes("escape");
    until(cx, "the disks put away", |cx| {
        !shows(cx, "machine-disks-card")
    });

    // However wide, the dials and the grids stand three to a row.
    cx.simulate_resize(gpui::size(gpui::px(2438.), gpui::px(1304.)));
    cx.run_until_parked();
    let at_y = |cx: &mut gpui::VisualTestContext, name: &'static str| {
        cx.debug_bounds(name).expect(name).origin.y
    };
    let first = at_y(cx, "now");
    assert_eq!(at_y(cx, "load-linux"), first, "the third card");
    assert!(at_y(cx, "load-windows") > first, "the fourth, below");

    // A window where the column still stands beside the load but the
    // card is wider than the room on its left: it opens under its entry.
    cx.simulate_resize(gpui::size(gpui::px(900.), gpui::px(1200.)));
    until(cx, "the column still beside the load", |cx| {
        let (Some(column), Some(load)) =
            (cx.debug_bounds("machine-column"), cx.debug_bounds("load"))
        else {
            return false;
        };
        column.left() >= load.right() && column.left() < gpui::px(560.)
    });
    click(cx, "machine-entry-Disks");
    until(cx, "the disks with no room on the left", |cx| {
        shows(cx, "machine-disks-card")
    });
    let card = cx.debug_bounds("machine-disks-card").unwrap();
    let entry = cx.debug_bounds("machine-entry-Disks").unwrap();
    assert!(card.top() >= entry.bottom(), "{card:?} under {entry:?}");
    cx.simulate_keystrokes("escape");
    until(cx, "the disks put away", |cx| {
        !shows(cx, "machine-disks-card")
    });

    // A narrow window: the column wraps above the load, and a card opens
    // under its entry, the window having no room on its left.
    cx.simulate_resize(gpui::size(gpui::px(700.), gpui::px(1200.)));
    until(cx, "the column above the load", |cx| {
        let (Some(column), Some(load)) =
            (cx.debug_bounds("machine-column"), cx.debug_bounds("load"))
        else {
            return false;
        };
        column.bottom() <= load.top()
    });
    click(cx, "machine-entry-Disks");
    until(cx, "the disks in a narrow window", |cx| {
        shows(cx, "machine-disks-card")
    });
    let card = cx.debug_bounds("machine-disks-card").unwrap();
    let entry = cx.debug_bounds("machine-entry-Disks").unwrap();
    assert!(card.top() >= entry.bottom(), "under the entry");
    cx.simulate_keystrokes("escape");
    until(cx, "the disks put away", |cx| {
        !shows(cx, "machine-disks-card")
    });
    cx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(1200.)));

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
