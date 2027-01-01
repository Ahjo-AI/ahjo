//! A command step's command as the coordinator runs it: in the step's
//! folder with the inputs in its environment, within its timeout and Limit
//! cards, its output capped, and cut short by a stop or a crash of the node
//! without running again until a person says so. The executor refuses
//! every seat: only the coordinator runs a command.
#[allow(dead_code)]
mod run_support;

use ahjo_relay_engine::{Coordinator, RunEvent, RunSettings, UnavailableExecutor};
use ahjo_relay_model::{ResumeRequest, RunProjection, RunStart};
use run_support::Scratch;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

/// One command step between the Input card and an End, with `extra` cards.
fn relay(command: &str, step: &str, extra: &str) -> String {
    format!(
        r#"schema = 9
id = "rel_cmd"
slug = "cmd"
title = "Command"
rev = 1

[[input_card]]
id = "inp"
title = "Input"
goal = "Run it"

[[step]]
id = "stp_run"
title = "Run it"
command = '''{command}'''
{step}
input = [{{ id = "port_in", label = "Input" }}]
output = [{{ id = "port_out", label = "Output" }}]

[[end]]
id = "end_done"
title = "Done"
outcome = "done"

[[wire]]
id = "edge_start"
from = "inp:out"
to = "stp_run:port_in"
{extra}"#
    )
}

const DONE: &str = r#"
[[wire]]
id = "edge_done"
from = "stp_run:port_out"
to = "end_done:in"
"#;

struct Node {
    root: Scratch,
    folder: PathBuf,
}

impl Node {
    fn new(relay: &str) -> Self {
        let root = Scratch::new();
        std::fs::write(root.0.join("relays/cmd.relay.toml"), relay).unwrap();
        let folder = root.0.parent().unwrap().join("folder");
        std::fs::create_dir_all(&folder).unwrap();
        Self { root, folder }
    }

    fn open(&self, root: &Path) -> Coordinator {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            match Coordinator::open(root, RunSettings::default(), Box::new(UnavailableExecutor)) {
                Ok(c) => return c,
                Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => panic!("open: {e}"),
            }
        }
    }

    fn start(&self, c: &Coordinator, brief: &str) -> String {
        self.start_step(c, brief, "")
    }

    /// Starts a run of one step, or of the whole relay without one.
    fn start_step(&self, c: &Coordinator, brief: &str, step: &str) -> String {
        c.start_relay(RunStart {
            step_id: step.into(),
            relay: "cmd".into(),
            input_card_id: "inp".into(),
            expected_rev: 1,
            cwd: self.folder.to_string_lossy().into_owned(),
            inputs: BTreeMap::from([("brief".into(), brief.into())]),
            ..Default::default()
        })
        .unwrap()
    }

    fn events(&self, root: &Path, id: &str) -> Vec<RunEvent> {
        ahjo_relay_engine::Ledger::new(root.join("runs").join(format!("{id}.ndjson")), id)
            .read()
            .unwrap()
    }

    fn until(&self, root: &Path, id: &str, what: &str, done: impl Fn(&[RunEvent]) -> bool) {
        let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
        while !done(&self.events(root, id)) {
            assert!(Instant::now() < deadline, "waited for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn settle(&self, c: &Coordinator, id: &str) -> RunProjection {
        let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
        loop {
            let run = c.run(id).unwrap();
            if run.r#final || run.status == "blocked" {
                return run;
            }
            assert!(Instant::now() < deadline, "run did not settle");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

fn started(events: &[RunEvent]) -> Vec<&RunEvent> {
    events
        .iter()
        .filter(|e| e.kind == "command_started")
        .collect()
}

fn ended(events: &[RunEvent]) -> Vec<&RunEvent> {
    events
        .iter()
        .filter(|e| e.kind == "command_ended")
        .collect()
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal 0 only asks whether the process exists.
    unsafe { libc::kill(pid, 0) == 0 }
}

#[test]
fn inputs_reach_the_command_as_values_in_its_folder_and_its_work_is_kept() {
    let node = Node::new(&relay(
        r#"printf '%s\n' "$brief"; cat; echo; pwd; echo made > made; echo oops >&2"#,
        "",
        DONE,
    ));
    let c = node.open(&node.root.0);
    // Shell words in an input are never run.
    let brief = "$(touch pwned); `touch pwned`";
    let id = node.start(&c, brief);
    let run = node.settle(&c, &id);
    assert_eq!(run.status, "succeeded");
    let events = node.events(&node.root.0, &id);
    let folder = started(&events)[0].data["folder"]
        .as_str()
        .unwrap()
        .to_owned();
    let attempts = c.attempts(&id, None).unwrap();
    let attempt = &attempts.steps[0].attempts[0];
    // The value as given; the routed input on stdin; the step's own folder.
    assert_eq!(
        attempt.outputs[0].text.text,
        format!("{brief}\n{brief}\n{folder}\nstderr:\noops\nexit code: 0")
    );
    assert_ne!(Path::new(&folder), node.folder.as_path());
    let command = attempt.command.as_ref().unwrap();
    assert_eq!(command.exit_code, Some(0));
    assert_eq!(
        (command.stdout_bytes, command.stderr_bytes),
        (2 * brief.len() as u64 + folder.len() as u64 + 3, 5)
    );
    // What the step made is the run's, as an agent's work is.
    assert_eq!(
        std::fs::read_to_string(node.folder.join("made")).unwrap(),
        "made\n"
    );
    assert!(!node.folder.join("pwned").exists());
    assert!(!Path::new(&folder).join("pwned").exists());
}

#[test]
fn a_long_output_keeps_its_start_and_end_and_says_it_was_cut() {
    let node = Node::new(&relay(
        "echo first; head -c 100000 /dev/zero | tr '\\0' a; echo; echo last",
        "",
        DONE,
    ));
    let c = node.open(&node.root.0);
    let id = node.start(&c, "go");
    assert_eq!(node.settle(&c, &id).status, "succeeded");
    let attempts = c.attempts(&id, None).unwrap();
    let attempt = &attempts.steps[0].attempts[0];
    let text = &attempt.outputs[0].text.text;
    assert!(text.starts_with("first\naaa"), "{text:.40}");
    assert!(text.ends_with("aaa\nlast\nexit code: 0"), "{text}");
    assert!(
        text.contains("\n[ahjo cut 83628 bytes here]\n"),
        "{}",
        text.len()
    );
    let command = attempt.command.as_ref().unwrap();
    assert!(command.truncated);
    assert_eq!(command.stdout_bytes, 100_012);
    assert!(ended(&node.events(&node.root.0, &id))[0].data["truncated"] == true);
}

#[test]
fn a_timeout_stops_the_whole_process_group_and_the_step_fails() {
    let node = Node::new(&relay(
        "sleep 300 & echo $! > child; echo working; sleep 300",
        "timeout_seconds = 1",
        DONE,
    ));
    let c = node.open(&node.root.0);
    let began = Instant::now();
    let id = node.start(&c, "go");
    let run = node.settle(&c, &id);
    assert!(began.elapsed() < Duration::from_secs(15));
    assert_eq!(run.status, "blocked");
    assert_eq!(run.block_code, "command_timed_out");
    assert_eq!(run.resume_policy, "explicit");
    let events = node.events(&node.root.0, &id);
    let folder = started(&events)[0].data["folder"]
        .as_str()
        .unwrap()
        .to_owned();
    let child: i32 = std::fs::read_to_string(Path::new(&folder).join("child"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    // Killed with its group, it counts as alive until init has reaped it,
    // which is long before its own 300 seconds are up.
    let deadline = Instant::now() + Duration::from_secs(20);
    while alive(child) {
        assert!(
            Instant::now() < deadline,
            "the command's own child outlived its timeout"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    let attempts = c.attempts(&id, None).unwrap();
    let command = attempts.steps[0].attempts[0].command.as_ref().unwrap();
    assert_eq!(
        command.stopped,
        Some(ahjo_relay_model::CommandStop::Timeout)
    );
    assert_eq!(command.exit_code, None);
    assert_eq!(command.output.as_ref().unwrap().text, "working\n");
}

#[test]
fn limit_cards_count_a_command_steps_attempts_and_time() {
    // A send-back loop: the gate fails the exit code, the step runs again,
    // and the step's Limit card stops it after two attempts.
    let gate = r#"
[[gate]]
id = "gate_ok"
title = "Ok?"
kinds = ["code"]
check = "exit_code"
check_version = "1"
check_value = "0"

[[limit]]
id = "lim_step"
title = "Twice"
scope = "stp_run"
attempts = 2
when_spent = "fail"

[[wire]]
id = "edge_check"
from = "stp_run:port_out"
to = "gate_ok:in"

[[wire]]
id = "edge_pass"
from = "gate_ok:pass"
to = "end_done:in"

[[wire]]
id = "edge_again"
from = "gate_ok:fail"
to = "stp_run:port_in"
"#;
    let node = Node::new(&relay("echo not yet; exit 3", "", gate));
    let c = node.open(&node.root.0);
    let id = node.start(&c, "go");
    let run = node.settle(&c, &id);
    assert_eq!(run.status, "failed");
    assert_eq!(started(&node.events(&node.root.0, &id)).len(), 2);

    // A time card stops a command that runs past it.
    let timed = r#"
[[limit]]
id = "lim_time"
title = "A second"
scope = "stp_run"
seconds = 1
when_spent = "fail"
"#;
    let node = Node::new(&relay("sleep 300", "", &format!("{DONE}{timed}")));
    let c = node.open(&node.root.0);
    let began = Instant::now();
    let id = node.start(&c, "go");
    let run = node.settle(&c, &id);
    assert!(began.elapsed() < Duration::from_secs(15));
    assert_eq!(run.status, "failed");
    let events = node.events(&node.root.0, &id);
    assert_eq!(ended(&events)[0].data["stopped"], "limit");
}

/// The command waits until the file its input names is there.
const WAITS: &str = r#"while [ ! -e "$brief" ]; do sleep 0.05; done; echo went"#;

fn resume(c: &Coordinator, id: &str) {
    c.resume(
        id,
        ResumeRequest {
            reason: "run it again".into(),
            ..Default::default()
        },
    )
    .unwrap();
}

#[test]
fn a_command_the_node_stopped_runs_again_only_when_a_person_resumes() {
    let node = Node::new(&relay(WAITS, "", DONE));
    let c = node.open(&node.root.0);
    let go = node.folder.parent().unwrap().join("go");
    let id = node.start(&c, go.to_str().unwrap());
    node.until(&node.root.0, &id, "the command to start", |e| {
        !started(e).is_empty()
    });
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
    let run = c.run(&id).unwrap();
    assert_eq!(run.block_code, "coordinator_shutdown");
    assert_eq!(
        run.resume_policy, "explicit",
        "it may have done half its work"
    );
    assert!(run.needs_you());
    assert_eq!(
        ended(&node.events(&node.root.0, &id))[0].data["stopped"],
        "shutdown"
    );
    drop(c);

    // The next node leaves it to the user.
    std::fs::write(&go, "").unwrap();
    let c = node.open(&node.root.0);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(c.run(&id).unwrap().status, "blocked");
    assert_eq!(started(&node.events(&node.root.0, &id)).len(), 1);

    resume(&c, &id);
    let run = node.settle(&c, &id);
    assert_eq!(run.status, "succeeded");
    let events = node.events(&node.root.0, &id);
    assert_eq!(started(&events).len(), 2);
    assert_eq!(started(&events)[1].attempt, 2);
}

/// The first attempt leaves a child running in its group and names it in
/// the file its input names; a later attempt finds the file and is done.
const LEAVES_A_CHILD: &str = r#"if [ -e "$brief" ]; then echo went; exit 0; fi
sleep 300 & echo $! > "$brief.new"; mv "$brief.new" "$brief"; wait"#;

/// The node's state as a crash leaves it, with each command's group still
/// running: the commands started and nothing after.
fn crashed(node: &Node) -> PathBuf {
    let crashed = node.root.0.parent().unwrap().join("crashed");
    let copied = std::process::Command::new("cp")
        .arg("-a")
        .args([&node.root.0, &crashed])
        .status()
        .unwrap();
    assert!(copied.success());
    crashed
}

/// The process ids in the file, once it has `count`.
fn children(file: &Path, count: usize) -> Vec<i32> {
    let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(20));
    loop {
        let text = std::fs::read_to_string(file).unwrap_or_default();
        if text.ends_with('\n') && text.lines().count() >= count {
            return text.lines().map(|line| line.parse().unwrap()).collect();
        }
        assert!(Instant::now() < deadline, "no {count} children: {text:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn dies(child: i32) {
    let deadline = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(10));
    while alive(child) {
        assert!(
            Instant::now() < deadline,
            "the command's child outlived the crash"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[cfg(target_os = "linux")]
#[test]
fn a_command_a_crash_cut_short_is_killed_and_waits_for_a_person() {
    let node = Node::new(&relay(LEAVES_A_CHILD, "", DONE));
    let c = node.open(&node.root.0);
    let marker = node.folder.parent().unwrap().join("child");
    let id = node.start(&c, marker.to_str().unwrap());
    let child = children(&marker, 1)[0];
    let crashed = crashed(&node);

    let recovered = node.open(&crashed);
    let events = node.events(&crashed, &id);
    let blocked = events.iter().rfind(|e| e.kind == "run_blocked").unwrap();
    assert_eq!(blocked.data["code"], "command_interrupted");
    assert_eq!(blocked.data["command_group_killed"], true);
    // What the command left running is gone before anyone can resume.
    dies(child);
    std::thread::sleep(Duration::from_millis(200));
    let events = node.events(&crashed, &id);
    assert!(!events.iter().any(|e| e.kind == "run_resumed"));
    assert_eq!(started(&events).len(), 1);

    resume(&recovered, &id);
    let run = node.settle(&recovered, &id);
    assert_eq!(run.status, "succeeded");
    node.settle(&c, &id);
    drop(c);
    let attempts = recovered.attempts(&id, None).unwrap();
    let tries = &attempts.steps[0].attempts;
    assert_eq!(tries.len(), 2);
    assert_eq!(tries[0].status, "stopped");
    assert_eq!(tries[1].outputs[0].text.text, "went\nexit code: 0");
}

/// A gate that `stp_two`, a command, judges once the first command is done.
const JUDGED: &str = r#"
[[step]]
id = "stp_two"
title = "Judge it"
command = '''if [ -e "$brief" ]; then echo went; exit 0; fi
sleep 300 & echo $! > "$brief.new"; mv "$brief.new" "$brief"; wait'''
input = [{ id = "port_in_two", label = "Input" }]
output = [{ id = "port_out_two", label = "Output" }]

[[gate]]
id = "gate_ok"
title = "Ok?"
kinds = ["judge"]

[[wire]]
id = "edge_gate"
from = "stp_run:port_out"
to = "gate_ok:in"

[[wire]]
id = "edge_judge"
from = "gate_ok:judge"
to = "stp_two:port_in_two"

[[wire]]
id = "edge_judged"
from = "stp_two:port_out_two"
to = "gate_ok:judge"

[[wire]]
id = "edge_pass"
from = "gate_ok:pass"
to = "end_done:in"

[[wire]]
id = "edge_fail"
from = "gate_ok:fail"
to = "end_done:in"
"#;

/// A command that judges for a gate is held as any other is, whether the
/// node stopped or crashed.
#[cfg(target_os = "linux")]
#[test]
fn a_judges_command_cut_short_waits_for_a_person() {
    // The first command starts before the judge's.
    held_when_cut_short("", 2);
}

#[cfg(target_os = "linux")]
#[test]
fn a_judges_command_run_alone_and_cut_short_waits_for_a_person() {
    held_when_cut_short("stp_two", 1);
}

/// Cuts the judge's command short once `starts` commands have started, by a
/// stop of the node and by a crash.
#[cfg(target_os = "linux")]
fn held_when_cut_short(step: &str, starts: usize) {
    for code in ["coordinator_shutdown", "command_interrupted"] {
        let node = Node::new(&relay("true", "", JUDGED));
        let first = node.open(&node.root.0);
        let marker = node.folder.parent().unwrap().join("child");
        let id = node.start_step(&first, marker.to_str().unwrap(), step);
        let child = children(&marker, 1)[0];
        let (root, first) = if code == "command_interrupted" {
            (crashed(&node), Some(first))
        } else {
            first
                .shutdown(Instant::now() + Duration::from_secs(10))
                .unwrap();
            drop(first);
            (node.root.0.clone(), None)
        };

        let c = node.open(&root);
        dies(child);
        std::thread::sleep(Duration::from_millis(200));
        let run = c.run(&id).unwrap();
        assert_eq!(run.block_code, code);
        assert!(run.needs_you(), "{run:?}");
        let events = node.events(&root, &id);
        let block = events.iter().rfind(|e| e.kind == "run_blocked").unwrap();
        assert_eq!(block.data["blocked_card_id"], "stp_two");
        assert!(!events.iter().any(|e| e.kind == "run_resumed"));
        assert_eq!(started(&events).len(), starts);
        resume(&c, &id);
        node.settle(&c, &id);
        assert_eq!(started(&node.events(&root, &id)).len(), starts + 1);
        if let Some(first) = first {
            node.settle(&first, &id);
        }
    }
}

/// A second command beside the first, which names each child it leaves in a
/// file of its own.
const BESIDE: &str = r#"
[[step]]
id = "stp_two"
title = "Beside it"
command = 'sleep 300 & echo $! >> "$brief.two"; wait'
input = [{ id = "port_in_two", label = "Input" }]
output = [{ id = "port_out_two", label = "Output" }]

[[wire]]
id = "edge_start_two"
from = "inp:out"
to = "stp_two:port_in_two"

[[wire]]
id = "edge_done_two"
from = "stp_two:port_out_two"
to = "end_done:in"
"#;

#[cfg(target_os = "linux")]
#[test]
fn every_command_a_crash_cut_short_is_killed() {
    let one = r#"sleep 300 & echo $! >> "$brief.one"; wait"#;
    let node = Node::new(&relay(one, "", &format!("{DONE}{BESIDE}")));
    let c = node.open(&node.root.0);
    let files = node.folder.parent().unwrap().join("child");
    let id = node.start(&c, files.to_str().unwrap());
    let files = ["one", "two"].map(|name| files.with_extension(name));
    let first = files.each_ref().map(|file| children(file, 1)[0]);
    let crashed = crashed(&node);

    let recovered = node.open(&crashed);
    first.into_iter().for_each(dies);
    resume(&recovered, &id);
    for (file, first) in files.iter().zip(first) {
        assert_ne!(children(file, 2)[1], first);
    }
    recovered
        .shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
}

/// Has the crash fall as the output of a step beside the command was being
/// kept: its work is there to keep, and nothing after says that it was.
fn while_keeping_an_output(ledger: &Path) {
    let text = std::fs::read_to_string(ledger).unwrap();
    let mut events: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let mut kept = events.last().unwrap().clone();
    kept["seq"] = (events.len() + 1).into();
    kept["type"] = "output_capture_pending".into();
    kept["card_id"] = "stp_two".into();
    kept["attempt"] = 1.into();
    kept["data"] = serde_json::json!({"status":"done","text":"made","outputs":{}});
    events.push(kept);
    let lines: String = events.iter().map(|event| format!("{event}\n")).collect();
    std::fs::write(ledger, lines).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn a_command_is_killed_also_where_the_crash_fell_as_an_output_was_kept() {
    let node = Node::new(&relay(LEAVES_A_CHILD, "", &format!("{DONE}{BESIDE}")));
    let c = node.open(&node.root.0);
    let marker = node.folder.parent().unwrap().join("child");
    let id = node.start(&c, marker.to_str().unwrap());
    let child = children(&marker, 1)[0];
    children(&marker.with_extension("two"), 1);
    let crashed = crashed(&node);
    while_keeping_an_output(&crashed.join(format!("runs/{id}.ndjson")));
    let recovered = node.open(&crashed);
    dies(child);
    let events = node.events(&crashed, &id);
    let block = events.iter().find(|e| e.kind == "run_blocked").unwrap();
    assert_eq!(block.data["command_group_killed"], true);
    assert_eq!(block.data["pending_output"]["step_id"], "stp_two");
    // The two start at once; it names the one whose command started first.
    let first = events.iter().find(|e| e.kind == "command_started").unwrap();
    assert_eq!(block.data["blocked_card_id"], first.card_id.as_str());
    std::thread::sleep(Duration::from_millis(200));
    assert!(recovered.run(&id).unwrap().needs_you());
    assert_eq!(started(&node.events(&crashed, &id)).len(), 2);
    drop(recovered);
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
}

/// Takes from the ledger what tells whose a command's group is.
fn forget_the_leaders(ledger: &Path) {
    let mut lines = String::new();
    for line in std::fs::read_to_string(ledger).unwrap().lines() {
        let mut event: serde_json::Value = serde_json::from_str(line).unwrap();
        if let Some(data) = event["data"].as_object_mut() {
            data.remove("leader_started");
            data.remove("boot_id");
        }
        lines += &format!("{event}\n");
    }
    std::fs::write(ledger, lines).unwrap();
}

#[test]
fn a_kept_output_starts_no_command_whose_leftovers_cannot_be_found() {
    let node = Node::new(&relay(LEAVES_A_CHILD, "", &format!("{DONE}{BESIDE}")));
    let c = node.open(&node.root.0);
    let marker = node.folder.parent().unwrap().join("child");
    let id = node.start(&c, marker.to_str().unwrap());
    children(&marker, 1);
    children(&marker.with_extension("two"), 1);
    let crashed = crashed(&node);
    let ledger = crashed.join(format!("runs/{id}.ndjson"));
    forget_the_leaders(&ledger);
    while_keeping_an_output(&ledger);
    let recovered = node.open(&crashed);
    assert!(recovered.run(&id).unwrap().needs_you());
    let block = node.events(&crashed, &id).pop().unwrap();
    assert_eq!(block.kind, "run_blocked");
    let reason = block.data["reason"].as_str().unwrap();
    assert!(reason.contains("may still be running"), "{reason}");
    assert_eq!(block.data["pending_output"]["step_id"], "stp_two");
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
}

/// Where a node cannot tell whose a process group is, it records only the
/// group's id, as on macOS.
#[test]
fn a_command_whose_leftovers_cannot_be_found_waits_for_a_person_after_a_crash() {
    let node = Node::new(&relay(LEAVES_A_CHILD, "", DONE));
    let c = node.open(&node.root.0);
    let marker = node.folder.parent().unwrap().join("child");
    let id = node.start(&c, marker.to_str().unwrap());
    let child = children(&marker, 1)[0];
    let crashed = crashed(&node);
    forget_the_leaders(&crashed.join(format!("runs/{id}.ndjson")));

    let recovered = node.open(&crashed);
    let run = recovered.run(&id).unwrap();
    assert!(run.needs_you(), "{run:?}");
    assert_eq!(run.resume_policy, "explicit");
    let events = node.events(&crashed, &id);
    let block = events.last().unwrap();
    assert_eq!(block.data["blocked_card_id"], "stp_run");
    let reason = block.data["reason"].as_str().unwrap();
    assert!(reason.contains("\"Run it\""), "{reason}");
    assert!(reason.contains("may still be running"), "{reason}");
    assert_eq!(started(&events).len(), 1);
    assert!(alive(child));
    // Whoever has looked says when it may run again.
    resume(&recovered, &id);
    assert_eq!(node.settle(&recovered, &id).status, "succeeded");
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
}

#[test]
fn a_stopped_command_keeps_the_end_of_both_streams() {
    let node = Node::new(&relay(
        "echo out; echo err >&2; sleep 300",
        "timeout_seconds = 1",
        DONE,
    ));
    let c = node.open(&node.root.0);
    let id = node.start(&c, "go");
    assert_eq!(node.settle(&c, &id).block_code, "command_timed_out");
    let attempts = c.attempts(&id, None).unwrap();
    let command = attempts.steps[0].attempts[0].command.as_ref().unwrap();
    assert_eq!(command.output.as_ref().unwrap().text, "out\nstderr:\nerr\n");
}

/// An exit_code gate takes only command steps' output: an Input card
/// feeding it, which no step check would see, is refused.
#[test]
fn an_exit_code_gate_refuses_what_no_command_made() {
    let relay = relay(
        "true",
        "",
        r#"
[[gate]]
id = "gate_ok"
title = "Ok?"
kinds = ["code"]
check = "exit_code"
check_version = "1"
check_value = "0"

[[wire]]
id = "edge_cmd"
from = "stp_run:port_out"
to = "end_done:in"

[[wire]]
id = "edge_input"
from = "inp:out"
to = "gate_ok:in"

[[wire]]
id = "edge_pass"
from = "gate_ok:pass"
to = "end_done:in"
"#,
    );
    let report = ahjo_relay_engine::validate(
        &ahjo_relay_model::Relay::parse(&relay).unwrap(),
        &ahjo_relay_engine::SavedAgentStore::new(
            ahjo_testkit::fresh_dir("cmd-agents").join("agents"),
        ),
        &ahjo_relay_engine::Harnesses::default(),
    );
    let refused: Vec<_> = report
        .errors
        .iter()
        .filter(|f| f.card_id == "gate_ok" && f.message.contains("command step feeding"))
        .map(|f| f.message.clone())
        .collect();
    assert_eq!(refused.len(), 1, "{:?}", report.errors);
    assert!(refused[0].contains("\"Input\""), "{refused:?}");
    assert!(!refused[0].contains("Run it"), "{refused:?}");
}

/// The example in the ahjo-swarm skill, wired between an Input card and two Ends,
/// runs as the skill says: `./check` in the run folder decides the route by
/// its exit code.
#[test]
fn the_skills_command_step_example_runs() {
    let skill = include_str!("../../../skills/ahjo-swarm/references/relays.md");
    let example = skill
        .split("## Command steps")
        .nth(1)
        .and_then(|s| s.split("```toml\n").nth(1))
        .and_then(|s| s.split("```").next())
        .expect("the skill's command step example");
    let relay = format!(
        r#"schema = 9
id = "rel_cmd"
slug = "cmd"
title = "Command"
rev = 1

[[input_card]]
id = "inp"
title = "Input"
inputs = [{{ name = "ask", kind = "file", required = true }}]

{example}
[[end]]
id = "end_done"
title = "Done"
outcome = "done"

[[end]]
id = "end_back"
title = "Sent back"
outcome = "rejected"

[[wire]]
id = "edge_start"
from = "inp:out"
to = "stp_check:port_in"

[[wire]]
id = "edge_check"
from = "stp_check:port_out"
to = "gate_clean:in"

[[wire]]
id = "edge_pass"
from = "gate_clean:pass"
to = "end_done:in"

[[wire]]
id = "edge_fail"
from = "gate_clean:fail"
to = "end_back:in"
"#
    );
    let report = ahjo_relay_engine::validate(
        &ahjo_relay_model::Relay::parse(&relay).unwrap(),
        &ahjo_relay_engine::SavedAgentStore::new(
            ahjo_testkit::fresh_dir("cmd-agents").join("agents"),
        ),
        &ahjo_relay_engine::Harnesses::default(),
    );
    assert!(report.errors.is_empty(), "{:?}", report.errors);
    let node = Node::new(&relay);
    std::fs::write(
        node.folder.join("check"),
        "#!/bin/sh\ngrep -q clean \"$2\" && echo clean && exit 0\necho flagged; exit 1\n",
    )
    .unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            node.folder.join("check"),
            std::fs::Permissions::from_mode(0o755),
        )
        .unwrap();
    }
    let c = node.open(&node.root.0);
    for (said, status) in [("clean", "succeeded"), ("dirty", "sent_back")] {
        let ask = node.folder.parent().unwrap().join(format!("{said}.json"));
        std::fs::write(&ask, said).unwrap();
        let id = c
            .start_relay(RunStart {
                relay: "cmd".into(),
                input_card_id: "inp".into(),
                expected_rev: 1,
                cwd: node.folder.to_string_lossy().into_owned(),
                inputs: BTreeMap::from([("ask".into(), ask.to_string_lossy().into_owned())]),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(node.settle(&c, &id).status, status, "{said}");
    }
}
