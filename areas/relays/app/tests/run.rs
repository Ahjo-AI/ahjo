#![cfg(unix)]
mod common;
use ahjo_app_kit::{Ask, Host, Mounted, Page, link::client::LinkState, mount};
use ahjo_core::NodeId;
use ahjo_node_kit::{Built, Listing, NodeClient, Setup};
use ahjo_relay_engine::{ExecutionSink, Executor, LabExecutor, StepExecution, StepResult};
use ahjo_term::Sessions;
use ahjo_testkit::app::{Door, Served, Started, Way, serve, until};
use ahjo_testkit::{
    node::Node,
    sessions::{self, FakeSessions},
};
use gpui::ParentElement;
use gpui::{
    App, Context, IntoElement, Modifiers, SystemNotificationResponse, TestAppContext,
    VisualTestContext, Window, point, px,
};
use serde_json::json;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::time::Duration;

/// What one test's relays area answers to: the node's fake sessions, the
/// step it holds until the test releases it, the frames its channels saw,
/// and whether reading a run fails.
struct Lab {
    sessions: OnceLock<Arc<FakeSessions>>,
    release: Mutex<Option<mpsc::Receiver<()>>>,
    watches: Mutex<Vec<Vec<u8>>>,
    fail_run_read: AtomicBool,
    /// Whether reading a relay or its layout fails.
    fail_relay_read: AtomicBool,
    /// Whether the step fails, once released.
    fail_step: AtomicBool,
    /// Edits of a relay are held until `edit_go`, then refused.
    refuse_edits: AtomicBool,
    edits_held: std::sync::atomic::AtomicUsize,
    edit_go: tokio::sync::Notify,
}
impl Lab {
    fn new(release: mpsc::Receiver<()>) -> Arc<Lab> {
        Arc::new(Lab {
            sessions: OnceLock::new(),
            release: Mutex::new(Some(release)),
            watches: Mutex::default(),
            fail_run_read: AtomicBool::new(false),
            fail_relay_read: AtomicBool::new(false),
            fail_step: AtomicBool::new(false),
            refuse_edits: AtomicBool::new(false),
            edits_held: Default::default(),
            edit_go: tokio::sync::Notify::new(),
        })
    }
}
struct ObservedArea(Arc<dyn ahjo_node_kit::Area>, Arc<Lab>);
struct ObservedChannel(Box<dyn ahjo_node_kit::Channel>, Arc<Lab>);
impl ahjo_node_kit::Channel for ObservedChannel {
    fn receive(&mut self, frame: Vec<u8>) -> ahjo_node_kit::BoxFuture<'_, ()> {
        self.1.watches.lock().unwrap().push(frame.clone());
        self.0.receive(frame)
    }
    fn next(&mut self) -> ahjo_node_kit::BoxFuture<'_, Option<Vec<u8>>> {
        self.0.next()
    }
}
impl ahjo_node_kit::Area for ObservedArea {
    fn routes(&self) -> axum::Router {
        self.0.routes()
    }
    fn commands(&self) -> Vec<ahjo_node_kit::Command> {
        self.0
            .commands()
            .into_iter()
            .map(|mut command| {
                if command.name == "relay_edit" {
                    let original = command.call.clone();
                    let lab = self.1.clone();
                    command.call = Arc::new(move |args| {
                        let (lab, original) = (lab.clone(), original.clone());
                        Box::pin(async move {
                            if lab.refuse_edits.load(Ordering::SeqCst) {
                                let go = lab.edit_go.notified();
                                lab.edits_held.fetch_add(1, Ordering::SeqCst);
                                go.await;
                                return Err(ahjo_core::Error::new("test_edit", "edit refused"));
                            }
                            original(args).await
                        })
                    });
                }
                if command.name == "relay_show" || command.name == "layout_show" {
                    let original = command.call.clone();
                    let lab = self.1.clone();
                    command.call = Arc::new(move |args| {
                        if lab.fail_relay_read.load(Ordering::SeqCst) {
                            Box::pin(async {
                                Err(ahjo_core::Error::new("test_relay_read", "test refused"))
                            })
                        } else {
                            original(args)
                        }
                    });
                }
                if command.name == "run_show" {
                    let original = command.call.clone();
                    let lab = self.1.clone();
                    command.call = Arc::new(move |args| {
                        if lab.fail_run_read.load(Ordering::SeqCst) {
                            Box::pin(async {
                                Err(ahjo_core::Error::new(
                                    "test_run_read",
                                    "test run read failure",
                                ))
                            })
                        } else {
                            original(args)
                        }
                    });
                }
                command
            })
            .collect()
    }
    fn channel(&self, client: ahjo_node_kit::Client) -> Option<Box<dyn ahjo_node_kit::Channel>> {
        self.0.channel(client).map(|channel| {
            Box::new(ObservedChannel(channel, self.1.clone())) as Box<dyn ahjo_node_kit::Channel>
        })
    }
    fn stop(&self) -> ahjo_node_kit::BoxFuture<'_, ()> {
        self.0.stop()
    }
}
struct Other;
impl gpui::Render for Other {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::div().child("Other page")
    }
}
impl Page for Other {
    const ID: &'static str = "other";
    const TITLE: &'static str = "Other";
}
fn other(host: Host, window: &mut Window, cx: &mut App) -> Mounted {
    mount(host, window, cx, |_, _, _| Other)
}

struct FakeSeatLab {
    runtime: tokio::runtime::Handle,
    lab: Arc<Lab>,
}
impl Executor for FakeSeatLab {
    fn execute_step(
        &self,
        execution: StepExecution,
        sink: ExecutionSink,
    ) -> Result<StepResult, ahjo_core::Error> {
        let sessions = self.lab.sessions.get().expect("fake Sessions").clone();
        let id = sessions.add(&format!("seat-{}", execution.step.id));
        self.runtime
            .block_on(async {
                let pane = sessions.active_pane(&id).await?;
                sessions
                    .deliver(pane, execution.input_text.clone(), true)
                    .await?;
                Ok::<_, anyhow::Error>(())
            })
            .map_err(|e| ahjo_core::Error::new("test", e.to_string()))?;
        // Only the first attempt waits for the test.
        let held = self.lab.release.lock().unwrap().take();
        if let Some(receiver) = held {
            receiver
                .recv_timeout(Duration::from_secs(20))
                .expect("test releases step");
        }
        if self.lab.fail_step.load(Ordering::SeqCst) {
            return Err(ahjo_core::Error::new("test_step", "disk full"));
        }
        LabExecutor.execute_step(execution, sink)
    }
}
fn build(setup: &Setup, lab: &Arc<Lab>) -> anyhow::Result<Built> {
    let built = ahjo_relays::build_with_executor(
        setup,
        Some(Box::new(FakeSeatLab {
            runtime: tokio::runtime::Handle::current(),
            lab: lab.clone(),
        })),
    )?;
    let lab = lab.clone();
    Ok(match built {
        Built::Now(area) => Built::Now(Arc::new(ObservedArea(area, lab))),
        Built::Then(finish) => Built::Then(Box::new(move |provided| {
            Ok(Arc::new(ObservedArea(finish(provided)?, lab)))
        })),
    })
}
fn start(required_journey: bool, lab: &Arc<Lab>) -> Served<std::path::PathBuf> {
    let lab = lab.clone();
    serve(move || async move {
        let relays = Listing {
            build: Box::leak(Box::new({
                let lab = lab.clone();
                move |setup: &Setup| build(setup, &lab)
            })),
            ..ahjo_relays::LISTING
        };
        let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, relays], "")
            .await
            .unwrap();
        assert!(lab.sessions.set(node.fake_sessions()).is_ok());
        // The board's gate is the user's, as an older board's may be, and
        // nobody can start a run on one: here a check decides it.
        let gated = include_str!("fixtures/gated.relay.toml").replace(
            "kinds = [\"user\"]",
            "kinds = [\"code\"]\ncheck = \"output_contains\"\ncheck_version = \"1\"\ncheck_value = \"lab-fake output\"",
        );
        let dir = node.dir().join("relays/relays");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("gated.relay.toml"), &gated).unwrap();
        std::fs::write(
            dir.join("admission-findings.relay.toml"),
            include_str!("fixtures/admission-findings.relay.toml"),
        )
        .unwrap();
        if required_journey {
            let journey = gated
                .replace("msn_gated", "msn_required_journey")
                .replace("slug = \"gated\"", "slug = \"required-journey\"")
                .replace("title = \"Gated\"", "title = \"Required journey\"")
                .replace(
                    "goal = \"Deliver the brief\"",
                    "goal = \"Deliver the brief\"\ninputs = [{ name = \"zeta\", kind = \"text\", required = true, description = \"Describe the project and its intended result. Include the details that the person starting the relay needs to make this input clear.\" }, { name = \"alpha\", kind = \"text\", required = true, description = \"Describe the change, including its constraints and the evidence needed to tell whether the result is complete.\" }]",
                );
            std::fs::write(dir.join("required-journey.relay.toml"), journey).unwrap();
        }
        let node_dir = node.dir().to_owned();
        Started::new(node, node_dir)
    })
}
fn click(cx: &mut VisualTestContext, selector: &str) {
    // Aim at the frame the click lands on: draw what changed since the
    // last frame first, so a head that just grew is not aimed at stale.
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let at = cx
        .debug_bounds(Box::leak(selector.to_owned().into_boxed_str()))
        .expect(selector)
        .center();
    cx.simulate_click(at, Modifiers::none());
}
#[gpui::test]
fn starts_a_run_sees_active_step_resumes_a_block_and_shows_admission_findings(
    cx: &mut TestAppContext,
) {
    let (release, receiver) = mpsc::channel();
    let lab = Lab::new(receiver);
    let running = start(false, &lab);
    let settings = std::env::temp_dir()
        .join(format!("ahjo-relays-run-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    cx.executor().allow_parking();
    cx.update(|cx| {
        ahjo_app_shell::prepare(cx);
        cx.set_app_identity("io.ahjo.test", "Ahjo test");
    });
    let (url, path) = (running.url.clone(), settings.clone());
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build, other],
            Some(url),
            Some(path),
            window,
            cx,
        )
    });
    // The Harness library asks to open a relay before its list has arrived.
    shell.update(cx, |s, cx| {
        let host = Host::new(s.hub()).for_page("harness", &[]);
        host.ask(
            Ask::Reveal {
                what: "relay".into(),
                id: "gated".into(),
                node: Some(NodeId(running.id.clone())),
                part: None,
                beside: false,
            },
            cx,
        )
        .unwrap();
    });
    until(cx, "link", |cx| {
        shell.read_with(cx, |s, cx| {
            s.hub().read(cx).fleet.here().state == LinkState::Open
        })
    });
    until(cx, "relay on its board", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    // A step chosen on the board opens its editor beside it, where Start
    // stays in the head.
    click(cx, "relay-card-fmn_work");
    until(cx, "step editor", |cx| {
        cx.debug_bounds("step-goal").is_some()
    });
    assert!(
        shell
            .read_with(cx, |s, cx| s.hub().read(cx).unsaved(cx))
            .is_empty()
    );
    click(cx, "step-goal");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Temporary");
    cx.run_until_parked();
    assert!(
        !shell
            .read_with(cx, |s, cx| s.hub().read(cx).unsaved(cx))
            .is_empty()
    );
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Do the work");
    cx.run_until_parked();
    assert!(
        shell
            .read_with(cx, |s, cx| s.hub().read(cx).unsaved(cx))
            .is_empty()
    );
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Deliver reviewed work");
    cx.run_until_parked();
    assert!(
        !shell
            .read_with(cx, |s, cx| s.hub().read(cx).unsaved(cx))
            .is_empty()
    );
    assert!(!cx.simulate_close());
    cx.run_until_parked();
    assert!(cx.debug_bounds("close-guard").is_some());
    click(cx, "close-stay");
    // A reveal cannot discard the draft; it is fulfilled after saving.
    shell.update(cx, |s, cx| {
        Host::new(s.hub())
            .for_page("test", &[])
            .ask(
                Ask::Reveal {
                    what: "relay".into(),
                    id: "gated".into(),
                    node: None,
                    part: Some("fmn_work".into()),
                    beside: false,
                },
                cx,
            )
            .unwrap();
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("step-goal").is_some());
    click(cx, "step-save");
    until(cx, "saved step", |cx| {
        cx.debug_bounds("step-goal").is_none()
    });
    until(cx, "queued relay reveal", |cx| {
        cx.debug_bounds("relay-reveal-fmn_work").is_some()
    });
    assert!(
        shell
            .read_with(cx, |s, cx| s.hub().read(cx).unsaved(cx))
            .is_empty()
    );
    let client_runtime = tokio::runtime::Runtime::new().unwrap();
    client_runtime.block_on(async {
        let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
        let relay = common::call(
            &client,
            "relay_show",
            serde_json::json!({"relay":"gated","full":true}),
        )
        .await
        .unwrap();
        assert_eq!(
            relay["relay"]["step"][0]["brief"]["goal"],
            "Deliver reviewed work"
        );
    });
    click(cx, "relay-card-fmn_work");
    until(cx, "the step's panel", |cx| {
        cx.debug_bounds("step-title").is_some()
    });
    click(cx, "step-title");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Typed");
    click(cx, "step-save");
    until(cx, "the typed title saved", |cx| {
        cx.debug_bounds("step-title").is_none()
    });
    cx.simulate_resize(gpui::size(px(1600.), px(1000.)));
    let run = start_run(&running, "hello");
    shell.update(cx, |s, cx| {
        Host::new(s.hub())
            .for_page("test", &[])
            .ask(
                Ask::Reveal {
                    what: "run".into(),
                    id: run,
                    node: Some(NodeId(running.id.clone())),
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap();
    });
    until(cx, "active step", |cx| {
        cx.debug_bounds("run-step-fmn_work-running").is_some()
            && cx.debug_bounds("run-sentence-running Typed").is_some()
    });
    for _ in 0..8 {
        let y = f32::from(cx.debug_bounds("run-abort").unwrap().center().y);
        if (100. ..800.).contains(&y) {
            break;
        }
        cx.simulate_event(gpui::ScrollEvent {
            position: point(px(700.), px(500.)),
            delta: gpui::ScrollDelta::Pixels(point(px(0.), px((500. - y).clamp(-400., 400.)))),
            modifiers: Default::default(),
            touch_phase: gpui::TouchPhase::Moved,
            source: gpui::ScrollSource::Pointer,
        });
        cx.run_until_parked();
    }
    click(cx, "run-abort");
    until(cx, "stop confirmation", |cx| {
        cx.debug_bounds("stop-run").is_some()
    });
    // It stands beside Stop, over or under it, not in the window's middle.
    let abort = cx.debug_bounds("run-abort").unwrap();
    let form = cx.debug_bounds("popup").unwrap();
    assert!(
        // Flush, give or take the half pixel a frame rounds to.
        (form.top() >= abort.bottom() - px(1.) && form.top() - abort.bottom() < px(16.))
            || (form.bottom() <= abort.top() && abort.top() - form.bottom() < px(16.)),
        "{form:?} beside {abort:?}"
    );
    assert!(
        form.left() <= abort.right() && form.right() >= abort.left(),
        "{form:?} over {abort:?}"
    );
    click(cx, "stop-reason");
    cx.simulate_input("Checking the stop dialog");
    click(cx, "stop-keep");
    until(cx, "stop dismissed", |cx| {
        cx.debug_bounds("stop-run").is_none()
    });
    let run_id = client_runtime.block_on(async {
        let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
        let runs = common::call(&client, "run_list", json!({})).await.unwrap();
        runs["runs"][0]["run_id"].as_str().unwrap().to_owned()
    });
    shell.update(cx, |s, cx| {
        let host = Host::new(s.hub()).for_page("test", &[]);
        host.ask(
            Ask::Reveal {
                what: "run".into(),
                id: run_id.clone(),
                node: Some(NodeId(running.id.clone())),
                part: Some("fmn_work".into()),
                beside: false,
            },
            cx,
        )
        .unwrap();
    });
    until(cx, "revealed run step", |cx| {
        cx.debug_bounds("run-reveal-fmn_work").is_some()
    });
    click(cx, "tab-other");
    until(
        cx,
        "relay list channel off while run channel stays on",
        |_| {
            let frames = lab.watches.lock().unwrap();
            frames
                .iter()
                .any(|frame| frame.as_slice() == [ahjo_relays_contract::WATCH, 0])
                && frames
                    .iter()
                    .any(|frame| frame.as_slice() == [ahjo_relays_contract::WATCH_RUNS, 1])
        },
    );
    assert!(
        !lab.watches
            .lock()
            .unwrap()
            .iter()
            .any(|frame| frame.as_slice() == [ahjo_relays_contract::WATCH_RUNS, 0])
    );
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.deactivate_window();
    assert!(!cx.update(|window, _| window.is_window_active()));
    lab.fail_step.store(true, Ordering::SeqCst);
    release.send(()).unwrap();
    until(cx, "hidden relays count", |cx| {
        cx.debug_bounds("relays-count-1").is_some()
    });
    assert!(cx.debug_bounds("tab-label-Relays").is_some());
    until(cx, "desktop notification", |cx| {
        !cx.shown_system_notifications().is_empty()
    });
    assert_eq!(cx.shown_system_notifications().len(), 1);
    assert_eq!(
        cx.shown_system_notifications()[0].title.as_ref(),
        "gated is blocked"
    );
    let tag = cx.shown_system_notifications()[0].tag.clone();
    cx.simulate_system_notification_response(SystemNotificationResponse {
        tag,
        action_id: None,
    });
    until(cx, "the Blocked section", |cx| {
        cx.debug_bounds("relays-section-blocked").is_some()
    });
    let group = cx.debug_bounds("relays-section-blocked").unwrap();
    let relay_selector = Box::leak(format!("relay-{}-gated", running.id).into_boxed_str());
    let relay = cx.debug_bounds(relay_selector).unwrap();
    assert!(group.origin.y < relay.origin.y, "the board under Blocked");
    // And above the next section, so it is in Blocked, not after it.
    let next = ["running", "recent", "other"]
        .iter()
        .filter_map(|name| {
            let selector = Box::leak(format!("relays-section-{name}").into_boxed_str());
            cx.debug_bounds(selector)
        })
        .map(|b| b.origin.y)
        .min_by(|a, b| a.partial_cmp(b).unwrap())
        .expect("the other boards fall in a later section");
    assert!(relay.origin.y < next, "the board before the next section");
    lab.fail_step.store(false, Ordering::SeqCst);
    // Its file name stands in until the relay is read.
    until(cx, "the relay's title", |cx| {
        cx.debug_bounds("run-relay-Gated").is_some()
    });
    until(cx, "the way on", |cx| {
        cx.debug_bounds("run-redispatch").is_some()
    });
    click(cx, "run-redispatch");
    until(cx, "count cleared", |cx| {
        cx.debug_bounds("relays-count-1").is_none()
    });
    assert_eq!(cx.shown_system_notifications().len(), 1);
    until(cx, "run finished", |cx| {
        cx.debug_bounds("run-step-end_done-done").is_some()
            || cx.debug_bounds("run-finished-succeeded").is_some()
    });
    // No repository, so nothing to land; a finished run can still be sent.
    assert!(cx.debug_bounds("run-land").is_none());
    assert!(cx.debug_bounds("run-send").is_some());
    shell.update(cx, |s, cx| {
        Host::new(s.hub())
            .for_page("test", &[])
            .ask(
                Ask::Reveal {
                    what: "relay".into(),
                    id: "gated".into(),
                    node: None,
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap();
    });
    // A comment on the whole relay is written from the relay's menu, at
    // the head of Activity.
    until(cx, "the relay's menu", |cx| {
        cx.debug_bounds("relay-more").is_some()
    });
    click(cx, "relay-more");
    until(cx, "relay comment", |cx| {
        cx.debug_bounds("menu-label-Comment on the relay").is_some()
    });
    click(cx, "menu-label-Comment on the relay");
    until(cx, "relay comment field", |cx| {
        cx.debug_bounds("flow-comment-field").is_some()
    });
    click(cx, "flow-comment-field");
    cx.simulate_input("A comment");
    cx.run_until_parked();
    assert!(
        !shell
            .read_with(cx, |s, cx| s.hub().read(cx).unsaved(cx))
            .is_empty()
    );
    click(cx, "flow-comment-save-relay");
    until(cx, "comment saved", |cx| {
        shell
            .read_with(cx, |s, cx| s.hub().read(cx).unsaved(cx))
            .is_empty()
    });
    let bad = format!("relay-{}-admission-findings", running.id);
    click(cx, &bad);
    until(cx, "bad relay", |cx| {
        cx.debug_bounds("relay-card-empty").is_some()
    });
    // It says how much it still lacks before it can run, listed under its
    // board.
    until(cx, "what it lacks", |cx| {
        cx.debug_bounds("relay-todo").is_some()
    });
    click(cx, "relay-todo");
    until(cx, "the to-do under the board", |cx| {
        cx.debug_bounds("canvas-findings").is_some()
    });
    let _ = std::fs::remove_dir_all(settings.parent().unwrap());
}

/// A choice on a card, still on its way to the node when the user clicks
/// elsewhere: refused, the card stays open with the reason, and what was
/// clicked is not done.
#[gpui::test]
fn a_choice_refused_after_a_click_elsewhere_keeps_its_card(cx: &mut TestAppContext) {
    let (_release, receiver) = mpsc::channel();
    let lab = Lab::new(receiver);
    let running = start(false, &lab);
    cx.executor().allow_parking();
    cx.update(|cx| {
        ahjo_app_shell::prepare(cx);
        cx.set_app_identity("io.ahjo.test", "Ahjo test");
    });
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build, other],
            Some(url),
            None,
            window,
            cx,
        )
    });
    cx.simulate_resize(gpui::size(px(1366.), px(768.)));
    shell.update(cx, |s, cx| {
        Host::new(s.hub())
            .for_page("test", &[])
            .ask(
                Ask::Reveal {
                    what: "relay".into(),
                    id: "gated".into(),
                    node: Some(NodeId(running.id.clone())),
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap();
    });
    until(cx, "the relay on its board", |cx| {
        cx.debug_bounds("relay-card-gate_review").is_some()
    });
    click(cx, "relay-card-gate_review");
    until(cx, "the gate's panel", |cx| {
        cx.debug_bounds("decider-judge").is_some()
    });
    lab.refuse_edits.store(true, Ordering::SeqCst);
    click(cx, "decider-judge");
    until(cx, "the choice sent", |_| {
        lab.edits_held.load(Ordering::SeqCst) == 1
    });
    click(cx, "relay-card-fmn_work");
    assert!(cx.debug_bounds("relays-error").is_none());
    lab.edit_go.notify_one();
    until(cx, "the refusal", |cx| {
        cx.debug_bounds("relays-error").is_some()
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("decider-judge").is_some(),
        "the gate's panel stays, and the step's does not open"
    );
}

/// Starts the app on Relays and Other, with Other shown, linked to `running`.
fn panel_app<'a>(
    cx: &'a mut TestAppContext,
    running: &Served<std::path::PathBuf>,
) -> (
    gpui::Entity<ahjo_app_shell::Shell>,
    &'a mut VisualTestContext,
) {
    cx.executor().allow_parking();
    cx.update(|cx| {
        ahjo_app_shell::prepare(cx);
        cx.set_app_identity("io.ahjo.test", "Ahjo test");
    });
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build, other],
            Some(url),
            None,
            window,
            cx,
        )
    });
    (shell, cx)
}

/// From another page, Ctrl+Shift+R opens the Relays panel with the keyboard
/// in its find; a run of a relay found there opens in the panel while the
/// page shown stays; Open on Relays shows that same run on the Relays page.
#[gpui::test]
fn the_panel_follows_a_run_beside_another_page_and_opens_it_on_relays(cx: &mut TestAppContext) {
    let (release, receiver) = mpsc::channel();
    let lab = Lab::new(receiver);
    let running = start(false, &lab);
    let (shell, cx) = panel_app(cx, &running);
    shell.update(cx, |s, cx| {
        Host::new(s.hub()).for_page("other", &[]).show(cx);
    });
    until(cx, "the other page", |cx| {
        shell.read_with(cx, |s, _| s.shown_page() == Some("other"))
    });
    cx.simulate_keystrokes("ctrl-shift-r");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("relays-panel").is_some(),
        "one press opens the panel"
    );
    until(cx, "the relays heard", |cx| {
        cx.debug_bounds("relays-panel-relay-gated").is_some()
    });
    // The keyboard is in the find: typing narrows, Enter opens.
    cx.simulate_input("gated");
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("relays-panel-relay-admission-findings")
            .is_none(),
        "the find narrows the list"
    );
    cx.simulate_keystrokes("enter");
    until(cx, "the relay in the panel", |cx| {
        cx.debug_bounds("relays-panel-open").is_some()
    });
    open_panel_run(cx, &start_run(&running, "from an agent"));
    assert!(
        shell.read_with(cx, |s, _| s.shown_page() == Some("other")),
        "a run opened in the panel leaves the page shown"
    );
    click(cx, "relays-panel-open");
    until(cx, "the same run on the Relays page", |cx| {
        shell.read_with(cx, |s, _| s.shown_page() == Some("relays"))
            && cx.debug_bounds("run-abort").is_some()
    });
    release.send(()).unwrap();
}

/// Editing a step on the Relays page, the user opens the Relays panel over
/// the editor and follows a run there: the page's draft stays, Open on
/// Relays refuses to drop it, and the editor's own tab brings it back, its
/// draft ready to save.
#[gpui::test]
fn the_panel_over_a_step_editor_keeps_its_draft(cx: &mut TestAppContext) {
    let (release, receiver) = mpsc::channel();
    let lab = Lab::new(receiver);
    let running = start(false, &lab);
    let (shell, cx) = panel_app(cx, &running);
    shell.update(cx, |s, cx| {
        Host::new(s.hub())
            .for_page("test", &[])
            .ask(
                Ask::Reveal {
                    what: "relay".into(),
                    id: "gated".into(),
                    node: Some(NodeId(running.id.clone())),
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap();
    });
    until(cx, "the relay's board", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    click(cx, "relay-card-fmn_work");
    until(cx, "the step editor", |cx| {
        cx.debug_bounds("step-goal").is_some()
    });
    click(cx, "step-goal");
    cx.simulate_keystrokes("ctrl-a");
    cx.simulate_input("Keep this draft");
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-shift-r");
    until(cx, "the panel's tab over the editor", |cx| {
        cx.debug_bounds("relays-panel-relay-gated").is_some()
            && cx.debug_bounds("step-goal").is_some()
    });
    click(cx, "relays-panel-relay-gated");
    open_panel_run(cx, &start_run(&running, "beside the draft"));
    click(cx, "relays-panel-open");
    until(cx, "the page says why it stays", |cx| {
        cx.debug_bounds("relays-error").is_some()
    });
    assert!(
        cx.debug_bounds("run-abort").is_none(),
        "the page keeps its draft rather than open the run"
    );
    assert!(
        cx.debug_bounds("step-goal").is_some(),
        "the editor is there"
    );
    click(cx, "step-save");
    until(cx, "saved", |cx| cx.debug_bounds("step-goal").is_none());
    until(cx, "the run asked for, once the draft is saved", |cx| {
        cx.debug_bounds("run-abort").is_some()
    });
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let doc = runtime.block_on(async {
        common::call(
            &client,
            "relay_show",
            json!({"relay": "gated", "full": true}),
        )
        .await
        .unwrap()
    });
    assert_eq!(doc["relay"]["step"][0]["brief"]["goal"], "Keep this draft");
    release.send(()).unwrap();
}

/// A live run's latest-step link on the overview opens that run with its latest
/// step inspected, although the run's board is read only after the press.
#[gpui::test]
fn the_latest_step_link_opens_the_run_with_that_step_inspected(cx: &mut TestAppContext) {
    let (release, receiver) = mpsc::channel();
    let lab = Lab::new(receiver);
    let running = start(false, &lab);
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let run = runtime.block_on(async {
        common::call(
            &client,
            "relay_run",
            json!({"relay": "gated", "input": "inp_start", "inputs": {"brief": "held"}}),
        )
        .await
        .unwrap()
    })["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let (shell, cx) = panel_app(cx, &running);
    shell.update(cx, |s, cx| {
        Host::new(s.hub()).for_page("relays", &[]).show(cx);
    });
    let link = Box::leak(format!("latest-step-{run}-1").into_boxed_str());
    until(cx, "the run's latest-step link on the overview", |cx| {
        cx.debug_bounds(link).is_some()
    });
    assert!(
        cx.debug_bounds("relays-board").is_none(),
        "no board read before the press"
    );
    click(cx, link);
    let detail = Box::leak(format!("run-detail-{run}").into_boxed_str());
    until(cx, "the run with its latest step inspected", |cx| {
        cx.debug_bounds(detail).is_some()
            && cx.debug_bounds("run-card-fmn_work").is_some()
            && cx.debug_bounds("run-attempt-1").is_some()
    });
    release.send(()).unwrap();
}

/// Starts a run of the gated relay, its step held, and gives its id.
/// Opens run `run` from the Relays panel's relay.
fn open_panel_run(cx: &mut VisualTestContext, run: &str) {
    let row: &'static str = Box::leak(format!("relays-panel-run-{run}").into_boxed_str());
    until(cx, "the run in the panel", |cx| {
        cx.debug_bounds(row).is_some()
    });
    click(cx, row);
    until(cx, "its input", |cx| {
        cx.debug_bounds("relays-panel-input").is_some()
    });
}

/// Starts a run of the gated relay by the command, as an agent does.
fn start_run(running: &Served<std::path::PathBuf>, brief: &str) -> String {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    runtime.block_on(async {
        common::call(
            &client,
            "relay_run",
            json!({"relay": "gated", "input": "inp_start", "inputs": {"brief": brief}}),
        )
        .await
        .unwrap()
    })["run_id"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Where the user is when a run they stopped has its answer, or none.
#[derive(Clone, Copy, PartialEq)]
enum At {
    Run,
    /// Another relay of the same page.
    Relay,
    /// Another tab, the run still open on Relays.
    Tab,
}

/// A run that is stopped, its step going on, so Stop waits for it. The user
/// goes to its relay and comes back: it is still being stopped, and is not
/// stopped twice. Then they go to `at`, and the run is stopped or, without
/// `answers`, its node goes before it can say so.
fn a_stopped_run_is_told(at: At, answers: bool, cx: &mut TestAppContext) {
    let (release, receiver) = mpsc::channel();
    let mut running = start(false, &Lab::new(receiver));
    let run = start_run(&running, "held");
    let door = Door::to(&running.url);
    running.url = door.url.clone();
    let (shell, cx) = panel_app(cx, &running);
    let reveal = |what: &str, id: &str, cx: &mut VisualTestContext| {
        let ask = Ask::Reveal {
            what: what.into(),
            id: id.into(),
            node: Some(NodeId(running.id.clone())),
            part: None,
            beside: false,
        };
        shell.update(cx, |s, cx| {
            let host = Host::new(s.hub()).for_page("test", &[]);
            host.ask(ask, cx).unwrap();
        });
    };
    reveal("run", &run, cx);
    until(cx, "the step under way", |cx| {
        cx.debug_bounds("run-step-fmn_work-running").is_some()
    });
    click(cx, "run-abort");
    until(cx, "stop confirmation", |cx| {
        cx.debug_bounds("stop-confirm").is_some()
    });
    click(cx, "stop-confirm");
    until(cx, "the stop on its way", |cx| {
        door.was_asked("run_abort") && cx.debug_bounds("run-stopping").is_some()
    });
    let to_relay = |cx: &mut VisualTestContext| {
        reveal("relay", "gated", cx);
        until(cx, "the relay", |cx| {
            cx.debug_bounds("relay-card-fmn_work").is_some()
                && cx.debug_bounds("run-stopping").is_none()
        });
    };
    to_relay(cx);
    reveal("run", &run, cx);
    until(cx, "the run, still being stopped", |cx| {
        cx.debug_bounds("run-stopping").is_some()
    });
    click(cx, "run-stopping");
    cx.run_until_parked();
    assert!(cx.debug_bounds("stop-confirm").is_none());
    match at {
        At::Run => {}
        At::Relay => to_relay(cx),
        At::Tab => {
            shell.update(cx, |s, cx| {
                Host::new(s.hub()).for_page("other", &[]).show(cx);
            });
            until(cx, "the other tab", |cx| {
                shell.read_with(cx, |s, _| s.shown_page() == Some("other"))
            });
        }
    }
    if answers {
        // A toast fades on a clock that the test does not wait for.
        let told = Rc::new(Cell::new(false));
        let frame = shell.read_with(cx, |s, cx| s.hub().read(cx).frame.clone());
        let _heard = cx.update(|_, cx| {
            let told = told.clone();
            cx.observe(&frame, move |frame, cx| {
                let toast = frame.read(cx).toast.as_ref();
                if toast.is_some_and(|t| t.text == "The run of “Gated” was stopped") {
                    told.set(true);
                }
            })
        });
        release.send(()).unwrap();
        until(cx, "that it was stopped", |_| told.get());
        return;
    }
    let node = running.id.clone();
    let name = shell.read_with(cx, |s, cx| Host::new(s.hub()).node_name(&node, cx));
    door.set(Way::Shut);
    let doubt = "The run of “Gated” may have been stopped: look before you do it again.";
    until(cx, doubt, |cx| {
        let status = shell.read_with(cx, |s, cx| {
            let frame = s.hub().read(cx).frame.read(cx);
            frame.status_shown().map(|said| said.text.clone())
        });
        match at {
            At::Relay | At::Tab => status.is_some_and(|said| said.ends_with(doubt)),
            At::Run => {
                let words = format!("run-error-{name} did not answer: no header end. {doubt}");
                cx.debug_bounds(Box::leak(words.into_boxed_str())).is_some()
            }
        }
    });
    release.send(()).unwrap();
}

/// (ahjo-y9tqk)
#[gpui::test]
fn a_stop_without_an_answer_may_have_been_done(cx: &mut TestAppContext) {
    a_stopped_run_is_told(At::Run, false, cx);
}

/// (ahjo-y9tqk)
#[gpui::test]
fn a_stop_without_an_answer_is_told_to_one_who_has_gone_on(cx: &mut TestAppContext) {
    a_stopped_run_is_told(At::Relay, false, cx);
}

/// (ahjo-y9tqk)
#[gpui::test]
fn a_stop_without_an_answer_is_told_on_another_tab(cx: &mut TestAppContext) {
    a_stopped_run_is_told(At::Tab, false, cx);
}

/// (ahjo-y9tqk)
#[gpui::test]
fn a_run_is_told_to_be_stopped_on_another_tab(cx: &mut TestAppContext) {
    a_stopped_run_is_told(At::Tab, true, cx);
}

/// Opened on Relays while the node answers no read, a run keeps its place;
/// Try again reads the relay and its layout too, so no error outlives what
/// it was about, and the panel's own read has its own retry (ahjo-lcfc,
/// ahjo-srum).
#[gpui::test]
fn try_again_on_a_run_clears_every_read_that_failed(cx: &mut TestAppContext) {
    let (release, receiver) = mpsc::channel();
    let lab = Lab::new(receiver);
    let running = start(false, &lab);
    let run = start_run(&running, "held");
    let (shell, cx) = panel_app(cx, &running);
    shell.update(cx, |s, cx| {
        Host::new(s.hub()).for_page("other", &[]).show(cx);
    });
    lab.fail_run_read.store(true, Ordering::SeqCst);
    lab.fail_relay_read.store(true, Ordering::SeqCst);
    cx.simulate_keystrokes("ctrl-shift-r");
    let card = format!("relays-panel-run-{run}");
    let shown: &'static str = Box::leak(card.clone().into_boxed_str());
    until(cx, "the run going now", |cx| {
        cx.debug_bounds(shown).is_some()
    });
    click(cx, &card);
    until(cx, "why its steps are missing", |cx| {
        cx.debug_bounds("relays-panel-steps-error").is_some()
    });
    click(cx, "relays-panel-open");
    let detail: &'static str = Box::leak(format!("run-detail-{run}").into_boxed_str());
    until(cx, "the run on Relays, its reads failed", |cx| {
        cx.debug_bounds(detail).is_some()
            && cx.debug_bounds("retry-run-definition").is_some()
            && cx.debug_bounds("retry-relay-definition").is_some()
    });
    lab.fail_run_read.store(false, Ordering::SeqCst);
    lab.fail_relay_read.store(false, Ordering::SeqCst);
    click(cx, "retry-run-definition");
    until(cx, "no error left", |cx| {
        cx.debug_bounds("run-error").is_none()
            && cx.debug_bounds("relays-error").is_none()
            && cx.debug_bounds("retry-relay-definition").is_none()
    });
    assert!(
        cx.debug_bounds(detail).is_some(),
        "the same run stays shown"
    );
    click(cx, "relays-panel-steps-retry");
    until(cx, "the panel's steps", |cx| {
        cx.debug_bounds("relays-panel-step-fmn_work").is_some()
            && cx.debug_bounds("relays-panel-steps-error").is_none()
    });
    release.send(()).unwrap();
}

/// A relay file written outside Ahjo shows in the open page's list, and an
/// edit that keeps the version shows on the open board (ahjo-t01k).
#[gpui::test]
fn a_relay_file_written_outside_shows_on_the_open_page(cx: &mut TestAppContext) {
    let (_release, receiver) = mpsc::channel();
    let lab = Lab::new(receiver);
    let running = start(false, &lab);
    let (shell, cx) = panel_app(cx, &running);
    shell.update(cx, |s, cx| {
        Host::new(s.hub()).for_page("relays", &[]).show(cx);
    });
    let row = |slug: &str| -> &'static str {
        Box::leak(format!("relay-{}-{slug}", running.id).into_boxed_str())
    };
    let (gated, outside) = (row("gated"), row("outside"));
    until(cx, "the list", |cx| cx.debug_bounds(gated).is_some());
    let file = running.value.join("relays/relays/outside.relay.toml");
    let written = include_str!("fixtures/gated.relay.toml")
        .replace("msn_gated", "msn_outside")
        .replace("slug = \"gated\"", "slug = \"outside\"");
    let newer = written.replace("rev = 1\n", "rev = 2\n");
    assert_ne!(newer, written);
    std::fs::write(&file, &newer).unwrap();
    until(cx, "the new file's row", |cx| {
        cx.debug_bounds(outside).is_some()
    });
    click(cx, outside);
    until(cx, "its board", |cx| {
        cx.debug_bounds("relay-card-end_done").is_some()
    });
    std::fs::write(
        &file,
        newer.replace("[[wire]]\nid = \"edge_start\"", "[[end]]\nid = \"end_more\"\ntitle = \"More\"\noutcome = \"done\"\n[[wire]]\nid = \"edge_start\""),
    )
    .unwrap();
    until(cx, "the edited board", |cx| {
        cx.debug_bounds("relay-card-end_more").is_some()
    });
    // Put back as it was, with the lower version it had then.
    std::fs::write(&file, &written).unwrap();
    until(cx, "the board put back", |cx| {
        cx.debug_bounds("relay-card-end_done").is_some()
            && cx.debug_bounds("relay-card-end_more").is_none()
    });
}

/// At 1600 px with Sessions open, a step's panel beside a run leaves the run
/// room to read: the list gives way, and comes back when it closes
/// (ahjo-5dks).
#[gpui::test]
fn a_steps_panel_leaves_the_run_room_to_read(cx: &mut TestAppContext) {
    let (release, receiver) = mpsc::channel();
    let lab = Lab::new(receiver);
    let running = start(false, &lab);
    let run = start_run(&running, "held");
    let (shell, cx) = panel_app(cx, &running);
    cx.simulate_resize(gpui::size(px(1600.), px(1000.)));
    shell.update(cx, |s, cx| {
        Host::new(s.hub()).for_page("relays", &[]).show(cx);
    });
    let link: &'static str = Box::leak(format!("latest-step-{run}-1").into_boxed_str());
    until(cx, "the run's latest step", |cx| {
        cx.debug_bounds(link).is_some()
    });
    assert!(cx.debug_bounds("relays-rail").is_some());
    click(cx, link);
    let detail: &'static str = Box::leak(format!("run-detail-{run}").into_boxed_str());
    until(cx, "the step beside the run", |cx| {
        cx.debug_bounds("run-attempt-1").is_some() && cx.debug_bounds("relays-rail").is_none()
    });
    let width = cx.debug_bounds(detail).unwrap().size.width;
    assert!(width >= px(350.), "the run keeps {width:?}");
    ahjo_testkit::app::click(cx, "panel-close");
    until(cx, "the list again", |cx| {
        cx.debug_bounds("relays-rail").is_some()
    });
    // A run's steps have no zoom of their own: the reset is the app's,
    // not that of the relay's canvas, which is not drawn (ahjo-fdjd).
    assert!(cx.debug_bounds("relays-board").is_none());
    shell.update(cx, |s, cx| {
        s.hub().update(cx, |h, cx| {
            h.settings.size = 105;
            cx.notify();
        })
    });
    cx.run_until_parked();
    cx.simulate_keystrokes("ctrl-0");
    cx.run_until_parked();
    assert_eq!(
        shell.read_with(cx, |s, cx| s.hub().read(cx).settings.size),
        100
    );
    release.send(()).unwrap();
}

/// A run that ended on Desk links to the ask its step posted, on the page
/// and in the panel (ahjo-hmfl).
#[gpui::test]
fn a_run_that_ended_on_desk_opens_its_ask(cx: &mut TestAppContext) {
    let (_release, receiver) = mpsc::channel();
    let lab = Lab::new(receiver);
    let running = start(false, &lab);
    std::fs::write(
        running.value.join("relays/relays/posts.relay.toml"),
        include_str!("fixtures/posts.relay.toml"),
    )
    .unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = NodeClient::new(Some(&format!("{}/", running.url))).unwrap();
    let run = runtime.block_on(async {
        let run = common::call(
            &client,
            "relay_run",
            json!({"relay": "posts", "input": "inp_start", "inputs": {"brief": "post it"}}),
        )
        .await
        .unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        common::call(&client, "run_wait", json!({"run": run, "until": "final"}))
            .await
            .unwrap();
        run
    });
    let url = "http://rig.example:18782/#AH7";
    let (shell, cx) = panel_app(cx, &running);
    shell.update(cx, |s, cx| {
        let host = Host::new(s.hub()).for_page("relays", &[]);
        host.ask(
            Ask::Reveal {
                node: None,
                what: "run".into(),
                id: run.clone(),
                part: None,
                beside: false,
            },
            cx,
        )
        .unwrap();
    });
    // The timeline comes with the relay, after the run, and moves the ask down.
    until(cx, "the ask under the run's timeline", |cx| {
        cx.debug_bounds("run-timeline").is_some() && cx.debug_bounds("run-desk-ask-AH7").is_some()
    });
    click(cx, "run-desk-ask-AH7");
    until(cx, "the ask opened", |cx| {
        cx.opened_url().as_deref() == Some(url)
    });
}
