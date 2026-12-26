#![cfg(unix)]
use ahjo_app_kit::{Ask, Host, Mounted, Page, ask::Answers, mount};
use ahjo_core::NodeId;
use ahjo_node_kit::{Built, Listing, Setup};
use ahjo_relay_engine::{ExecutionSink, Executor, LabExecutor, StepExecution, StepResult};
use ahjo_testkit::app::{Served, Started, click, serve, until};
use ahjo_testkit::{node::Node, sessions};
use gpui::{
    App, AppContext, Context, InteractiveElement, IntoElement, ParentElement, TestAppContext,
    VisualTestContext, Window, div, point, px,
};
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// What the toy Files page was asked to open, in this test's app.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<Ask>>>);
impl gpui::Global for Asked {}
/// Answers as Files does: a beside ask opens the file in the window's
/// panel, beside the page that asked.
struct ToyFiles(Host, Asked);
struct Opened;
impl gpui::Render for Opened {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .debug_selector(|| "opened-file".into())
            .child("Opened file")
    }
}
impl ahjo_app_kit::panel::PanelView for Opened {
    fn label(&self, _: &gpui::App) -> gpui::SharedString {
        "Opened file".into()
    }
    fn head(&mut self, _: &mut Window, _: &mut Context<Self>) -> gpui::AnyElement {
        div().child("Opened file").into_any_element()
    }
}
impl gpui::Render for ToyFiles {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().child("Files")
    }
}
impl Page for ToyFiles {
    const ID: &'static str = "toy-files";
    const TITLE: &'static str = "Files";
    const ANSWERS: &'static [Answers] = &[Answers::OpenPath];
    fn answer(&mut self, ask: Ask, _: &'static str, _: &mut Window, cx: &mut Context<Self>) {
        if ask.beside() {
            let view = cx.new(|_| Opened);
            self.0
                .show_panel(ahjo_app_kit::panel::Panel::new("file", view), cx);
        }
        self.1.0.lock().unwrap().push(ask);
    }
}
fn toy_files(host: Host, window: &mut Window, cx: &mut App) -> Mounted {
    let asked = cx.global::<Asked>().clone();
    mount(host, window, cx, |host, _, _| ToyFiles(host, asked))
}
struct Scripted;
impl Executor for Scripted {
    fn execute_step(
        &self,
        request: StepExecution,
        sink: ExecutionSink,
    ) -> Result<StepResult, ahjo_core::Error> {
        let judge = request.step.id == "fmn_judge";
        let attempt = request.attempt;
        let path = request.artifact_dir.join("result.png");
        let mut result = LabExecutor.execute_step(request, sink)?;
        if judge {
            let verdict = if attempt == 1 { "fail" } else { "pass" };
            let reason = if attempt == 1 {
                "add coverage"
            } else {
                "covered"
            };
            let text = format!(
                "```ahjo-verdict\n{}\n```",
                json!({"verdict":verdict,"reason":reason,"evidence":[]})
            );
            result.text = text.clone();
            for output in result.outputs.values_mut() {
                output["text"] = json!(text);
            }
        } else {
            std::fs::write(&path, include_bytes!("fixtures/output.png")).unwrap();
            result.outputs["port_out"]["ref"] = json!(path);
        }
        Ok(result)
    }
}
fn build(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_relays::build_with_executor(setup, Some(Box::new(Scripted)))
}
const RELAYS: Listing = Listing {
    build: &build,
    ..ahjo_relays::LISTING
};
fn relay() -> String {
    let solo = include_str!("fixtures/solo-lab.relay.toml");
    let judge = solo
        .split("[[step]]")
        .nth(1)
        .unwrap()
        .split("[[end]]")
        .next()
        .unwrap()
        .replace("fmn_work", "fmn_judge")
        .replace("seat_work", "seat_judge");
    let work = solo
        .replace("label = \"Result\"", "label = \"Result\"\nkind = \"file\"")
        .replace("to = \"end_done:in\"", "to = \"gate_review:in\"");
    format!(
        "{work}\n[[step]]{judge}\n[[gate]]\nid = \"gate_review\"\ntitle = \"Review\"\nkinds = [\"judge\"]\n[[wire]]\nid = \"edge_pass\"\nfrom = \"gate_review:pass\"\nto = \"end_done:in\"\n[[wire]]\nid = \"edge_fail\"\nfrom = \"gate_review:fail\"\nto = \"fmn_work:port_in\"\n[[wire]]\nid = \"edge_judge\"\nfrom = \"gate_review:judge\"\nto = \"fmn_judge:port_in\"\n[[wire]]\nid = \"edge_return\"\nfrom = \"fmn_judge:port_out\"\nto = \"gate_review:judge\"\n"
    )
}
struct Fixture {
    run: String,
    evidence: Value,
    attempts: Value,
}
fn start() -> Served<Fixture> {
    serve(move || async move {
        let node = Node::start(
            &[
                sessions::LISTING,
                ahjo_issue::LISTING,
                ahjo_files::LISTING,
                RELAYS,
            ],
            "[files]\nroots = ['/tmp']\n",
        )
        .await
        .unwrap();
        let dir = node.dir().join("relays/relays");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hello.relay.toml"), relay()).unwrap();
        let result = node.call("relay_run", json!({"relay":"hello","input":"inp_hello","inputs":{"brief":"ship"},"cwd":node.dir()})).await.unwrap();
        let id = result["run_id"].as_str().unwrap().to_owned();
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let answer = node.call("run_show", json!({"run":id})).await.unwrap();
            let state = &answer["state"];
            if state["final"] == true || state["status"] == "blocked" {
                assert_eq!(state["status"], "succeeded", "{state}");
                break;
            }
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let evidence = node
            .call("run_show", json!({"run":id,"evidence":true}))
            .await
            .unwrap();
        let attempts = node
            .call("run_show", json!({"run":id,"attempts":true}))
            .await
            .unwrap();
        Started::new(
            node,
            Fixture {
                run: id,
                evidence,
                attempts,
            },
        )
    })
}
fn reveal_control(cx: &mut VisualTestContext, selector: &str) {
    let selector: &'static str = Box::leak(selector.to_owned().into_boxed_str());
    for _ in 0..10 {
        let Some(bounds) = cx.debug_bounds(selector) else {
            cx.run_until_parked();
            continue;
        };
        let y = f32::from(bounds.center().y);
        if (100. ..800.).contains(&y) {
            return;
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
}
#[gpui::test]
fn evidence_links_and_attempt_images(cx: &mut TestAppContext) {
    let asked = Asked::default();
    cx.update(|cx| cx.set_global(asked.clone()));
    let running = start();
    cx.executor().allow_parking();
    cx.update(|cx| {
        ahjo_app_shell::prepare(cx);
        cx.set_app_identity("io.ahjo.evidence-test", "Ahjo evidence test");
    });
    let settings = std::env::temp_dir()
        .join(format!("ahjo-evidence-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build, toy_files],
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
                    node: Some(NodeId(running.id.clone())),
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap();
    });
    until(cx, "relay on its board", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    shell.update(cx, |shell, cx| {
        Host::new(shell.hub())
            .for_page("test", &[])
            .ask(
                Ask::Reveal {
                    what: "run".into(),
                    id: running.run.clone(),
                    node: Some(NodeId(running.id.clone())),
                    part: None,
                    beside: false,
                },
                cx,
            )
            .unwrap();
    });
    let e = &running.evidence["evidence"];
    let problem = e["problems"]
        .as_array()
        .unwrap()
        .iter()
        // A step shows the latest of its problems.
        .rfind(|p| p["reason"]["text"] == "add coverage")
        .unwrap();
    let problem_selector = format!(
        "run-problem-{}-add coverage",
        problem["seq"].as_u64().unwrap()
    );
    until(cx, "failed verdict", |cx| {
        cx.debug_bounds(Box::leak(problem_selector.clone().into_boxed_str()))
            .is_some()
    });
    // In a narrow window with both lists open the run's name and number
    // stay in its head, and what had no room is in its "…" menu.
    let wide = cx.update(|window, _| window.viewport_size());
    cx.simulate_resize(gpui::size(px(1000.), px(700.)));
    until(cx, "the narrow head", |cx| {
        cx.debug_bounds("run-number-1")
            .is_some_and(|n| n.right() <= px(1000.))
    });
    let number = cx.debug_bounds("run-number-1").unwrap();
    let name = cx.debug_bounds("run-relay-Hello").unwrap();
    let more = cx.debug_bounds("run-more").unwrap();
    assert!(name.size.width >= px(200.), "{name:?}");
    assert!(number.right() <= name.right() && more.right() <= px(1000.));
    click(cx, "run-more");
    until(cx, "the folded actions", |cx| {
        cx.debug_bounds("menu-label-Send to session").is_some()
    });
    cx.simulate_keystrokes("escape");
    cx.simulate_resize(wide);
    let files = e["files"].as_array().unwrap();
    let (index, file) = files
        .iter()
        .enumerate()
        .find(|(_, f)| f["path"].as_str().unwrap().ends_with("result.png"))
        .unwrap();
    let file_path = file["path"].as_str().unwrap().to_owned();
    let file_selector = format!("run-file-{index}");
    until(cx, "file", |cx| {
        cx.debug_bounds(Box::leak(file_selector.clone().into_boxed_str()))
            .is_some()
    });
    click(cx, &file_selector);
    until(cx, "file ask", |_| !asked.0.lock().unwrap().is_empty());
    until(cx, "the file shown beside the run", |cx| {
        cx.debug_bounds("opened-file").is_some() && cx.debug_bounds("panel-right").is_some()
    });
    assert_eq!(
        asked.0.lock().unwrap().last().unwrap(),
        &Ask::OpenPath {
            node: NodeId(running.id.clone()),
            path: file_path,
            beside: true
        }
    );
    // A step offers the brief of its latest attempt.
    let briefs = e["briefs"].as_array().unwrap();
    let brief = briefs
        .iter()
        .rfind(|b| b["step_id"] == briefs[0]["step_id"])
        .unwrap();
    let brief_selector = format!("run-brief-{}", brief["dispatch_seq"].as_u64().unwrap());
    click(cx, &brief_selector);
    until(cx, "brief ask", |_| asked.0.lock().unwrap().len() >= 2);
    assert_eq!(
        asked.0.lock().unwrap().last().unwrap(),
        &Ask::OpenPath {
            node: NodeId(running.id.clone()),
            path: brief["path"].as_str().unwrap().into(),
            beside: true
        }
    );
    until(cx, "steps", |cx| {
        cx.debug_bounds("run-step-fmn_work-done").is_some()
    });
    reveal_control(cx, "run-step-attempts-fmn_work");
    click(cx, "run-step-attempts-fmn_work");
    until(cx, "flow attempts window", |cx| {
        cx.debug_bounds("attempts-window").is_some()
    });
    click(cx, "attempts-close");
    until(cx, "flow attempts closed", |cx| {
        cx.debug_bounds("attempts-window").is_none()
    });
    cx.simulate_event(gpui::ScrollEvent {
        position: point(px(700.), px(500.)),
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-800.))),
        modifiers: Default::default(),
        touch_phase: gpui::TouchPhase::Moved,
        source: gpui::ScrollSource::Pointer,
    });
    cx.run_until_parked();
    reveal_control(cx, "run-step-attempts-fmn_work");
    click(cx, "run-step-attempts-fmn_work");
    // Both attempts sit side by side, their pictures in one row.
    until(cx, "both decoded images", |cx| {
        cx.debug_bounds("attempt-image-1").is_some() && cx.debug_bounds("attempt-image-2").is_some()
    });
    let a = cx.debug_bounds("attempt-image-1").unwrap();
    let b = cx.debug_bounds("attempt-image-2").unwrap();
    assert!(
        a.origin.x < b.origin.x && (a.origin.y - b.origin.y).abs() < px(1.),
        "images must be side by side: {a:?}, {b:?}"
    );
    // The keys choose an attempt.
    let chosen = |cx: &mut VisualTestContext, n: usize| {
        let selector = ["attempt-chosen-1", "attempt-chosen-2"][n - 1];
        until(cx, selector, |cx| cx.debug_bounds(selector).is_some());
    };
    cx.simulate_keystrokes("left");
    chosen(cx, 1);
    cx.simulate_keystrokes("end");
    chosen(cx, 2);
    cx.simulate_keystrokes("home");
    chosen(cx, 1);
    cx.simulate_keystrokes("2");
    chosen(cx, 2);
    // Ctrl+= shows fewer, larger; Ctrl+0 fits both again.
    let wide = cx.debug_bounds("attempt-card-1").unwrap().size.width;
    cx.simulate_keystrokes("ctrl-=");
    until(cx, "one attempt across", |cx| {
        cx.debug_bounds("attempt-card-1")
            .is_some_and(|b| b.size.width > wide * 1.5)
    });
    cx.simulate_keystrokes("ctrl-0");
    until(cx, "both attempts fit", |cx| {
        cx.debug_bounds("attempt-card-1")
            .is_some_and(|b| (b.size.width - wide).abs() < px(1.))
    });
    // A picture opens large; the arrows go to the same picture in the
    // other attempt, and Escape comes back to the attempts.
    click(cx, "attempt-image-1");
    until(cx, "the picture large", |cx| {
        cx.debug_bounds("attempt-picture-of-1").is_some()
    });
    cx.simulate_keystrokes("right");
    until(cx, "the other attempt's picture", |cx| {
        cx.debug_bounds("attempt-picture-of-2").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "back at the attempts", |cx| {
        cx.debug_bounds("attempt-picture").is_none() && cx.debug_bounds("attempts-window").is_some()
    });
    cx.simulate_keystrokes("escape");
    until(cx, "closed attempts", |cx| {
        cx.debug_bounds("attempts-window").is_none()
    });
}

/// On the run's board each step links what went in and what came out, and
/// its attempt numbers switch the links to that attempt (desk AH56, AH57).
#[gpui::test]
fn the_board_links_a_steps_brief_and_outputs_beside_it(cx: &mut TestAppContext) {
    let asked = Asked::default();
    cx.update(|cx| cx.set_global(asked.clone()));
    let running = start();
    cx.executor().allow_parking();
    cx.update(|cx| {
        ahjo_app_shell::prepare(cx);
        cx.set_app_identity("io.ahjo.board-links-test", "Ahjo board links test");
    });
    let settings = std::env::temp_dir()
        .join(format!("ahjo-board-links-{}", std::process::id()))
        .join("app.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    let url = running.url.clone();
    let (shell, cx) = cx.add_window_view(move |window, cx| {
        ahjo_app_shell::start(
            &[ahjo_relays_app::build, toy_files],
            Some(url),
            Some(settings),
            window,
            cx,
        )
    });
    let reveal = |what: &str, id: &str| Ask::Reveal {
        what: what.into(),
        id: id.into(),
        node: Some(NodeId(running.id.clone())),
        part: None,
        beside: false,
    };
    let ask =
        |ask: Ask, shell: &mut ahjo_app_shell::Shell, cx: &mut Context<ahjo_app_shell::Shell>| {
            Host::new(shell.hub())
                .for_page("test", &[])
                .ask(ask, cx)
                .unwrap();
        };
    shell.update(cx, |shell, cx| ask(reveal("relay", "hello"), shell, cx));
    until(cx, "relay on its board", |cx| {
        cx.debug_bounds("relay-card-fmn_work").is_some()
    });
    shell.update(cx, |shell, cx| ask(reveal("run", &running.run), shell, cx));
    until(cx, "the run", |cx| cx.debug_bounds("run-graph").is_some());
    click(cx, "run-graph");
    until(cx, "the step's links and attempts", |cx| {
        cx.debug_bounds("board-links-fmn_work").is_some()
            && cx.debug_bounds("board-attempt-fmn_work-1").is_some()
            && cx.debug_bounds("board-link-fmn_work-1-0").is_some()
    });
    // The gate's ports stand clear of its gatehouse and its card.
    let at = |cx: &mut VisualTestContext, selector: &'static str| {
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("no {selector}"))
    };
    let content = at(cx, "gate-content-gate_review");
    let way_in = at(cx, "gate-port-gate_review:in");
    let pass = at(cx, "gate-port-gate_review:pass");
    let fail = at(cx, "gate-port-gate_review:fail");
    assert!(way_in.right() < content.left() && pass.left() > content.right());
    assert!(fail.top() > content.bottom() && fail.right() < content.left());
    let work = running.attempts["attempts"]["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["step_id"] == "fmn_work")
        .unwrap();
    let output = |n: usize| {
        work["attempts"][n - 1]["outputs"][0]["path"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert_ne!(output(1), output(2));
    let brief = |n: i64| {
        running.evidence["evidence"]["briefs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|b| b["step_id"] == "fmn_work" && b["attempt"] == n)
            .unwrap()["path"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let opened = |cx: &mut VisualTestContext, link: &str, path: String| {
        let before = asked.0.lock().unwrap().len();
        click(cx, link);
        until(cx, "the link's ask", |_| {
            asked.0.lock().unwrap().len() > before
        });
        assert_eq!(
            asked.0.lock().unwrap().last().unwrap(),
            &Ask::OpenPath {
                node: NodeId(running.id.clone()),
                path,
                beside: true
            },
            "{link}"
        );
    };
    // The latest attempt's, until another is chosen.
    opened(cx, "board-link-fmn_work-1-0", output(2));
    until(cx, "the file beside the board", |cx| {
        cx.debug_bounds("opened-file").is_some() && cx.debug_bounds("relay-canvas").is_some()
    });
    opened(cx, "board-link-fmn_work-0-0", brief(2));
    click(cx, "board-attempt-fmn_work-1");
    opened(cx, "board-link-fmn_work-1-0", output(1));
    opened(cx, "board-link-fmn_work-0-0", brief(1));
    // The gate's verdict on the attempt shown reads whole beside the board,
    // as a file does, not over it.
    click(cx, "board-verdict-gate_review");
    until(cx, "the verdict read whole beside the board", |cx| {
        cx.debug_bounds("text-panel").is_some() && cx.debug_bounds("relay-canvas").is_some()
    });
    assert!(cx.debug_bounds("attempt-reader").is_none());

    // The step's details card links the same outputs, and its link still
    // opens through Files beside the board (fcwk.21).
    click(cx, "relay-card-fmn_work");
    until(cx, "the step's card", |cx| {
        cx.debug_bounds("run-details-link-1-0").is_some()
    });
    opened(cx, "run-details-link-1-0", output(1));
    until(cx, "the file beside the board, the card gone", |cx| {
        cx.debug_bounds("opened-file").is_some()
            && cx.debug_bounds("relay-canvas").is_some()
            && cx.debug_bounds("run-details").is_none()
    });
}
