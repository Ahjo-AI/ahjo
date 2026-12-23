//! Evidence and attempts through the same CLI and typed node commands as a user.
use ahjo_node_kit::{Built, Listing, Setup};
use ahjo_relay_engine::{ExecutionSink, Executor, LabExecutor, StepExecution, StepResult};
use ahjo_testkit::{node::Node, sessions};
use serde_json::{Value, json};

struct Scripted {
    /// Whether the working step writes a file in its copy, and one lands in
    /// the run folder from outside meanwhile.
    writes: bool,
    /// A run folder the judge changes behind the attempts' backs, when a
    /// test sets one: someone else editing it while the run goes on.
    intrude: Option<std::path::PathBuf>,
}
impl Executor for Scripted {
    fn execute_step(
        &self,
        request: StepExecution,
        sink: ExecutionSink,
    ) -> Result<StepResult, ahjo_core::Error> {
        let judge = request.step.id == "fmn_judge";
        let attempt = request.attempt;
        let pick = !request.pick_attempts.is_empty();
        let best = request
            .step
            .brief
            .as_ref()
            .is_some_and(|b| b.goal.contains("alwaysfail"));
        let goal = request.step.brief.as_ref().map_or("", |b| b.goal.as_str());
        if self.writes && !judge && goal.contains("undo") && attempt > 1 {
            std::fs::remove_dir_all(request.cwd.join("notes")).unwrap();
            return Err(ahjo_core::Error::new("seat_stuck", "no record of the turn"));
        }
        if self.writes && !judge {
            std::fs::create_dir_all(request.cwd.join("notes")).unwrap();
            std::fs::write(request.cwd.join("notes/own.md"), "the step's").unwrap();
            if let Some(folder) = &self.intrude {
                std::fs::write(folder.join("outside.md"), "someone else's").unwrap();
            }
            if goal.contains("socket") {
                // Bound at a short path: a socket's own path is limited.
                let short = self.intrude.as_ref().unwrap().with_file_name("s");
                drop(std::os::unix::net::UnixListener::bind(&short).unwrap());
                std::fs::rename(short, request.cwd.join("socket")).unwrap();
            }
            if goal.contains("stuck") {
                return Err(ahjo_core::Error::new("seat_stuck", "no record of the turn"));
            }
        }
        let mut result = LabExecutor.execute_step(request, sink)?;
        if judge && let Some(folder) = &self.intrude {
            for n in 0..12 {
                std::fs::write(
                    folder.join(format!("edited-{attempt}-{n:02}")),
                    "by someone else",
                )
                .unwrap();
            }
        }
        if judge {
            let text = if pick {
                "```ahjo-pick\n{\"attempt\":2,\"reason\":\"best\",\"evidence\":[]}\n```"
            } else if attempt == 1 || best {
                "```ahjo-verdict\n{\"verdict\":\"fail\",\"reason\":\"add coverage\",\"evidence\":[]}\n```"
            } else {
                "```ahjo-verdict\n{\"verdict\":\"pass\",\"reason\":\"covered\",\"evidence\":[]}\n```"
            };
            result.text = text.into();
            for output in result.outputs.values_mut() {
                output["text"] = json!(text);
            }
        }
        Ok(result)
    }
}
fn build(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_relays::build_with_executor(
        setup,
        Some(Box::new(Scripted {
            writes: false,
            intrude: None,
        })),
    )
}
const LAB: Listing = Listing {
    build: &build,
    ..ahjo_relays::LISTING
};
/// The lab, its judge editing the node's folder behind the attempts.
const INTRUDING: Listing = Listing {
    build: &|setup| {
        let intrude = Some(setup.dir.clone());
        ahjo_relays::build_with_executor(
            setup,
            Some(Box::new(Scripted {
                writes: false,
                intrude,
            })),
        )
    },
    ..ahjo_relays::LISTING
};
/// The lab, its step writing in its copy while someone else writes the run
/// folder.
const WRITING: Listing = Listing {
    build: &|setup| {
        let intrude = Some(setup.dir.join("shared"));
        ahjo_relays::build_with_executor(
            setup,
            Some(Box::new(Scripted {
                writes: true,
                intrude,
            })),
        )
    },
    ..ahjo_relays::LISTING
};
fn relay(best: bool) -> String {
    let solo =
        include_str!("../../../../engine/relays/tests/parity/runs/relays/solo-lab.relay.toml");
    let judge = solo
        .split("[[step]]")
        .nth(1)
        .unwrap()
        .split("[[end]]")
        .next()
        .unwrap()
        .replace("fmn_work", "fmn_judge")
        .replace("seat_work", "seat_judge")
        .replace(
            "Return a short result using the supplied output contract.",
            if best { "alwaysfail" } else { "judge" },
        );
    let work = solo
        .replace("label = \"Result\"", "label = \"Result\"\nkind = \"file\"")
        .replace("to = \"end_done:in\"", "to = \"gate_review:in\"");
    format!(
        "{work}\n[[step]]{judge}\n[[gate]]\nid = \"gate_review\"\ntitle = \"Review\"\nkinds = [\"judge\"]\n[[wire]]\nid = \"edge_pass\"\nfrom = \"gate_review:pass\"\nto = \"end_done:in\"\n[[wire]]\nid = \"edge_fail\"\nfrom = \"gate_review:fail\"\nto = \"fmn_work:port_in\"\n[[wire]]\nid = \"edge_judge\"\nfrom = \"gate_review:judge\"\nto = \"fmn_judge:port_in\"\n[[wire]]\nid = \"edge_return\"\nfrom = \"fmn_judge:port_out\"\nto = \"gate_review:judge\"\n{}",
        if best {
            "[[limit]]\nid = \"lim_cap\"\ntitle = \"Cap\"\nscope = \"fmn_work\"\nattempts = 2\nwhen_spent = \"best\"\n"
        } else {
            ""
        }
    )
}
async fn cli(node: &Node, args: &[&str]) -> Value {
    let mut args: Vec<String> = args.iter().map(|s| (*s).into()).collect();
    args.extend(["--node".into(), format!("{}/", node.url()), "--json".into()]);
    let mut out = Vec::new();
    assert_eq!(
        ahjo_node_kit::cli::run("run", &args, &mut out)
            .await
            .unwrap(),
        0
    );
    serde_json::from_slice(&out).unwrap()
}
async fn start(node: &Node, relay: String) -> String {
    start_in(node, relay, node.dir()).await
}
async fn start_in(node: &Node, relay: String, cwd: &std::path::Path) -> String {
    let root = node.dir().join("relays/relays");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("hello.relay.toml"), relay).unwrap();
    let answer = node
        .call(
            "relay_run",
            json!({"relay":"hello","input":"inp_hello","inputs":{"brief":"ship"},"cwd":cwd}),
        )
        .await
        .unwrap();
    answer["run_id"].as_str().unwrap().to_owned()
}

async fn run(node: &Node, best: bool) -> String {
    let id = start(node, relay(best)).await;
    let waited = node
        .call("run_wait", json!({"run":id,"timeout":60}))
        .await
        .unwrap();
    assert!(
        waited["status"] == "succeeded" || waited["status"] == "picked",
        "{waited}"
    );
    id
}
#[tokio::test(flavor = "multi_thread")]
async fn cli_and_commands_report_problems_briefs_files_and_picked_attempts() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    let id = run(&node, false).await;
    let evidence = cli(&node, &["show", &id, "--evidence"]).await;
    let evidence = &evidence["evidence"];
    assert!(
        evidence["problems"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["reason"]["text"] == "add coverage")
    );
    for step in ["fmn_work", "fmn_judge"] {
        assert!(
            evidence["briefs"]
                .as_array()
                .unwrap()
                .iter()
                .any(|b| b["step_id"] == step
                    && std::path::Path::new(b["path"].as_str().unwrap()).is_absolute())
        );
    }
    assert!(evidence["files"].as_array().unwrap().iter().any(|f| {
        let path = std::path::Path::new(f["path"].as_str().unwrap());
        f["step_id"] == "fmn_work"
            && path.is_absolute()
            && path.metadata().unwrap().len() == f["size"].as_u64().unwrap()
    }));
    let filtered = cli(&node, &["show", &id, "--evidence", "--step", "fmn_judge"]).await;
    assert!(
        filtered["evidence"]["briefs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["step_id"] == "fmn_judge")
    );
    assert!(
        filtered["evidence"]["files"]
            .as_array()
            .unwrap()
            .iter()
            .all(|b| b["step_id"] == "fmn_judge")
    );
    let command = node
        .call(
            "run_show",
            json!({"run":id,"evidence":true,"step":"fmn_judge"}),
        )
        .await
        .unwrap();
    assert_eq!(command["evidence"], filtered["evidence"]);
    let missing = node
        .call("run_show", json!({"run":"run_missing","evidence":true}))
        .await
        .unwrap_err();
    assert_eq!(missing.code, "unknown_run");
    let mut out = Vec::new();
    let args = vec![
        "show".into(),
        "run_missing".into(),
        "--evidence".into(),
        "--node".into(),
        format!("{}/", node.url()),
        "--json".into(),
    ];
    assert_eq!(
        ahjo_node_kit::cli::run("run", &args, &mut out)
            .await
            .unwrap(),
        1
    );
    let pick = run(&node, true).await;
    let attempts = cli(&node, &["show", &pick, "--attempts", "--step", "fmn_work"]).await;
    let steps = attempts["attempts"]["steps"].as_array().unwrap();
    assert_eq!(steps.len(), 1);
    let attempts = steps[0]["attempts"].as_array().unwrap();
    assert_eq!(attempts.len(), 2);
    assert!(
        attempts
            .iter()
            .all(|a| a["verdicts"][0]["verdict"] == "fail")
    );
    assert!(attempts[0]["picked"].is_null());
    assert_eq!(attempts[1]["picked"]["trigger"], "when_spent");
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn show_puts_a_spent_limit_and_its_resume_command_first() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, LAB], "")
        .await
        .unwrap();
    let draft = format!(
        "{}\n[[limit]]\nid = \"lim_stop\"\ntitle = \"Try once\"\nscope = \"fmn_work\"\nattempts = 1\nwhen_spent = \"stop\"\n",
        relay(false)
    );
    // A limit that waits (stop) is from before AH160: a run an older node
    // started.
    let state = ahjo_relay_engine::Store::root_in(node.dir());
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("old-node-runs"), "").unwrap();
    let id = start(&node, draft).await;
    let waiting = cli(&node, &["wait", &id, "--timeout", "60"]).await;
    assert_eq!(waiting["status"], "blocked", "{waiting}");
    let shown = cli(&node, &["show", &id]).await;
    assert_eq!(shown["state"]["block_code"], "limit_reached");
    assert_eq!(shown["next"], waiting["next"]);
    let reason = shown["why"].as_str().unwrap();
    assert!(reason.contains("attempts"), "{shown}");
    let address = format!("{}/", node.url());
    let expected = format!("ahjo run resume --node {address} {id} --grant --reason '<reason>'");
    assert_eq!(shown["next"][0], expected);
    let args = ["show", &id, "--node", &address].map(str::to_owned);
    let mut output = Vec::new();
    assert_eq!(
        ahjo_node_kit::cli::run("run", &args, &mut output)
            .await
            .unwrap(),
        0
    );
    let output = String::from_utf8(output).unwrap();
    assert_eq!(
        output.lines().next(),
        Some(format!("why: {reason}").as_str())
    );
    assert!(
        output.find(&expected).unwrap() < output.find("state").unwrap(),
        "{output}"
    );
    let resumed = cli(
        &node,
        &["resume", &id, "--grant", "--reason", "one more review"],
    )
    .await;
    assert_eq!(resumed["run"]["run_id"], id);
    let finished = cli(&node, &["wait", &id, "--until", "final", "--timeout", "60"]).await;
    assert_eq!(finished["status"], "succeeded", "{finished}");
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_run_folder_changed_under_an_attempt_blocks_with_its_resume_command() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, INTRUDING], "")
        .await
        .unwrap();
    let id = start(&node, relay(false)).await;
    let waiting = cli(&node, &["wait", &id, "--timeout", "60"]).await;
    assert_eq!(waiting["status"], "blocked", "{waiting}");
    let shown = cli(&node, &["show", &id]).await;
    assert_eq!(shown["state"]["block_code"], "folder_workspace_conflict");
    let why = shown["why"].as_str().unwrap();
    assert!(why.contains("edited-"), "{why}");
    assert!(why.contains("then resume the run"), "{why}");
    // More paths than a reason names: run show has every one of them.
    assert!(why.contains("24 paths, "), "{why}");
    let address = format!("{}/", node.url());
    assert!(
        why.contains(&format!(
            "`ahjo run show --node {address} {id} --changed` lists all of them"
        )),
        "{why}"
    );
    // run show counts them and names the first ten; the flag lists all.
    assert_eq!(shown["changed_count"], 24, "{shown}");
    assert_eq!(
        shown["changed_paths"].as_array().unwrap().len(),
        10,
        "{shown}"
    );
    let every = cli(&node, &["show", &id, "--changed"]).await;
    let changed = every["changed_paths"].as_array().unwrap();
    assert_eq!(changed.len(), 24, "{every}");
    assert!(
        changed
            .iter()
            .all(|p| p.as_str().unwrap().starts_with("edited-"))
    );
    assert_eq!(
        shown["next"],
        json!([format!("ahjo run resume --node {address} {id}")]),
        "{shown}"
    );
    assert_eq!(waiting["next"], shown["next"]);
    node.stop().await;
}

/// ahjo-rrlz: another session wrote two files in the run folder while a
/// seat worked, and the evidence named those and not the seat's own.
#[tokio::test(flavor = "multi_thread")]
async fn written_is_what_a_step_changed_in_its_copy_and_never_what_others_wrote() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, WRITING], "")
        .await
        .unwrap();
    let shared = node.dir().join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    let own = shared.canonicalize().unwrap().join("notes/own.md");
    let solo =
        include_str!("../../../../engine/relays/tests/parity/runs/relays/solo-lab.relay.toml");

    // The step landed: its file is in the run folder.
    let id = start_in(&node, solo.into(), &shared).await;
    let done = cli(&node, &["wait", &id, "--until", "final", "--timeout", "60"]).await;
    assert_eq!(done["status"], "succeeded", "{done}");
    assert!(shared.join("outside.md").exists() && own.exists());
    let shown = cli(&node, &["show", &id, "--evidence"]).await;
    let written = &shown["evidence"]["written"];
    assert_eq!(written, &json!([{"path":own,"size":10}]), "{shown}");

    // The step stopped before it finished: its file is in its own copy.
    std::fs::remove_dir_all(shared.join("notes")).unwrap();
    let stuck = solo.replace(
        "Return a short result using the supplied output contract.",
        "stuck",
    );
    let id = start_in(&node, stuck, &shared).await;
    let waiting = cli(&node, &["wait", &id, "--timeout", "60"]).await;
    assert_eq!(waiting["status"], "blocked", "{waiting}");
    let shown = cli(&node, &["show", &id, "--evidence"]).await;
    let written = shown["evidence"]["written"].as_array().unwrap();
    assert_eq!(written.len(), 1, "{shown}");
    assert_eq!(written[0]["path"], json!(own));
    assert!(!own.exists());
    let copy = std::fs::read_to_string(written[0]["copy"].as_str().unwrap()).unwrap();
    assert_eq!(copy, "the step's");

    // A copy that cannot be read costs the list, not the block's reason.
    let socket = solo.replace(
        "Return a short result using the supplied output contract.",
        "stuck with a socket",
    );
    let id = start_in(&node, socket, &shared).await;
    let waiting = cli(&node, &["wait", &id, "--timeout", "60"]).await;
    assert_eq!(waiting["status"], "blocked", "{waiting}");
    let evidence = cli(&node, &["show", &id, "--evidence"]).await["evidence"].take();
    assert_eq!(evidence["truncated"], true, "{evidence}");
    let problems = evidence["problems"].as_array().unwrap();
    assert!(
        problems.iter().any(|p| p["code"] == "seat_stuck"),
        "{evidence}"
    );
    node.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn written_follows_the_last_attempt_of_a_step_its_gate_sent_back() {
    let node = Node::start(&[sessions::LISTING, ahjo_issue::LISTING, WRITING], "")
        .await
        .unwrap();
    let shared = node.dir().join("shared");
    std::fs::create_dir_all(&shared).unwrap();
    let own = shared.canonicalize().unwrap().join("notes/own.md");

    // Passed on its second attempt, and the folder changed under it: the
    // attempt waits in its copy, and the judge's edits are not the step's.
    let id = start_in(&node, relay(false), &shared).await;
    let waiting = cli(&node, &["wait", &id, "--timeout", "60"]).await;
    assert_eq!(waiting["status"], "blocked", "{waiting}");
    let shown = cli(&node, &["show", &id, "--evidence"]).await;
    let written = shown["evidence"]["written"].as_array().unwrap();
    assert_eq!(written.len(), 1, "{shown}");
    assert_eq!(written[0]["path"], json!(own));
    assert!(std::path::Path::new(written[0]["copy"].as_str().unwrap()).exists());

    // The second attempt took back what the first wrote, then stopped.
    let undo = relay(false).replace(
        "Return a short result using the supplied output contract.",
        "undo",
    );
    let id = start_in(&node, undo, &shared).await;
    let waiting = cli(&node, &["wait", &id, "--timeout", "60"]).await;
    assert_eq!(waiting["status"], "blocked", "{waiting}");
    let evidence = cli(&node, &["show", &id, "--evidence"]).await["evidence"].take();
    let problems = evidence["problems"].as_array().unwrap();
    assert!(
        problems.iter().any(|p| p["code"] == "seat_stuck"),
        "{evidence}"
    );
    assert!(
        evidence["written"].as_array().is_none_or(Vec::is_empty),
        "{evidence}"
    );
    node.stop().await;
}
