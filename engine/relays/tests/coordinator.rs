use ahjo_relay_engine::{
    Coordinator, ExecutionSink, Executor, LabExecutor, RunSettings, StepExecution, StepResult,
};
use ahjo_relay_model::RunStart;
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
struct Scratch(std::path::PathBuf);
impl Scratch {
    fn new() -> Self {
        let mut b = [0; 8];
        getrandom::fill(&mut b).unwrap();
        let p = std::env::temp_dir()
            .join(format!("ahjo-99-coord-{}", u64::from_ne_bytes(b)))
            .join("relays");
        std::fs::create_dir_all(p.join("relays")).unwrap();
        std::fs::write(
            p.join("relays/hello.relay.toml"),
            include_str!("parity/runs/relays/solo-lab.relay.toml"),
        )
        .unwrap();
        Self(p)
    }

    fn lock_state(&self) -> std::fs::File {
        // A finished worker can still hold the coordinator while publishing
        // its last update. Acquire the writer lock before rewriting run files.
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(self.0.join("coordinator.lock"))
            .unwrap();
        lock.lock().unwrap();
        lock
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}
fn request() -> RunStart {
    RunStart {
        relay: "hello".into(),
        input_card_id: "inp_hello".into(),
        expected_rev: 1,
        inputs: BTreeMap::from([("brief".into(), "hello".into())]),
        ..Default::default()
    }
}
/// Waits for the run to end: a minute, as a busy machine can take many
/// times its usual half second (ahjo-vzpd), and if not, says where it stopped.
fn wait_final(c: &Coordinator, id: &str) {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let run = c.run(id).unwrap();
        if run.r#final {
            return;
        }
        let kinds: Vec<&str> = run.events.iter().map(|e| e.kind.as_str()).collect();
        // A blocked run is not final until someone resumes or cancels it: its
        // last event says what stopped it.
        assert!(
            Instant::now() < deadline,
            "run {id} is still {} after a minute, its events {kinds:?}, the last {:?}",
            run.status,
            run.events.last()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_legacy_dispatch_is_migrated_and_the_run_still_replays() {
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c.start_relay(request()).unwrap();
    wait_final(&c, &id);
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
    let before = c.run(&id).unwrap();
    drop(c);
    let state_lock = dir.lock_state();

    let path = dir.0.join("runs").join(format!("{id}.ndjson"));
    let mut old = String::new();
    let mut replaced = false;
    for line in std::fs::read_to_string(&path).unwrap().lines() {
        let mut event: serde_json::Value = serde_json::from_str(line).unwrap();
        if event["type"] == "seat_dispatch" {
            let dispatch = event["data"].as_object_mut().unwrap();
            let name = dispatch.remove("session").unwrap();
            assert!(name.as_str().unwrap().starts_with("hello-work-"));
            assert_eq!(
                dispatch.remove("session_ref").unwrap(),
                format!("lab:{}", name.as_str().unwrap())
            );
            dispatch.insert("sessionStem".into(), "seat_work".into());
            dispatch.insert("sessionRef".into(), "terminal:hello-work".into());
            replaced = true;
        }
        old.push_str(&serde_json::to_string(&event).unwrap());
        old.push('\n');
    }
    assert!(replaced);
    // A ledger from before its schema was written says none.
    std::fs::write(
        &path,
        old.replacen(
            &format!("\"schema\":{},", ahjo_relay_engine::LEDGER_SCHEMA),
            "",
            1,
        ),
    )
    .unwrap();

    state_lock.unlock().unwrap();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let after = c.run(&id).unwrap();
    assert!(after.r#final);
    assert_eq!(after.status, before.status);
    assert_eq!(after.event_count, before.event_count);
    let migrated = std::fs::read_to_string(&path).unwrap();
    let ledger = ahjo_relay_engine::Ledger::new(&path, &id).read().unwrap();
    let dispatch = ledger
        .iter()
        .find(|event| event.kind == "seat_dispatch")
        .unwrap();
    assert!(!migrated.contains("sessionStem"), "{migrated}");
    assert_eq!(dispatch.data["session"], "hello-work");
    assert_eq!(dispatch.data["session_ref"], "terminal:hello-work");
    drop(c);

    let _c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    assert_eq!(std::fs::read_to_string(&path).unwrap(), migrated);
}

#[test]
fn shutdown_block_with_completed_evidence_keeps_it_on_open_without_sending_again() {
    struct CompletedOnly;
    impl Executor for CompletedOnly {
        fn execute_step(
            &self,
            request: StepExecution,
            sink: ExecutionSink,
        ) -> Result<StepResult, ahjo_relay_engine::Error> {
            LabExecutor
                .execute_step(request, sink)
                .map_err(|error| error.message)
                .map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
        }
        fn recover_completed(
            &self,
            dispatch: ahjo_relay_engine::OpenDispatch,
        ) -> Option<StepResult> {
            LabExecutor.recover_completed(dispatch)
        }
    }
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c.start_relay(request()).unwrap();
    wait_final(&c, &id);
    drop(c);
    let path = dir.0.join("runs").join(format!("{id}.ndjson"));
    let text = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<_> = text.lines().collect();
    let cut = lines
        .iter()
        .position(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap()["type"] == "seat_dispatch"
        })
        .unwrap();
    let dispatch: serde_json::Value = serde_json::from_str(lines[cut]).unwrap();
    std::fs::write(&path, lines[..=cut].join("\n") + "\n").unwrap();
    ahjo_relay_engine::Ledger::new(&path, &id).append(ahjo_relay_engine::RunEvent { kind:"run_blocked".into(), timestamp:"2026-01-01T00:00:00Z".into(), data:serde_json::json!({"code":"coordinator_shutdown","resume_allowed":true,"resume_policy":"restart","open_dispatches":[dispatch["data"]]}).as_object().unwrap().clone(), ..Default::default() }).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let c = loop {
        match Coordinator::open(&dir.0, RunSettings::default(), Box::new(CompletedOnly)) {
            Ok(c) => break c,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => panic!("open: {e}"),
        }
    };
    // The restart caused this block, so the restart takes the run up again
    // (ahjo-y33) and keeps the seat's finished work instead of sending it.
    assert!(resumed_after_restart(&dir.0, &id));
    wait_final(&c, &id);
    let p = c.run(&id).unwrap();
    assert_eq!(p.status, "succeeded");
    assert_eq!(
        p.events
            .iter()
            .filter(|e| e.kind == "seat_dispatch")
            .count(),
        1
    );
}

#[test]
fn completed_dispatch_without_evidence_requires_reattach_or_redispatch() {
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c.start_relay(request()).unwrap();
    wait_final(&c, &id);
    drop(c);
    let path = dir.0.join("runs").join(format!("{id}.ndjson"));
    let text = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<_> = text.lines().collect();
    let cut = lines
        .iter()
        .position(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap()["type"] == "seat_result"
        })
        .unwrap();
    std::fs::write(&path, lines[..=cut].join("\n") + "\n").unwrap();
    std::fs::remove_file(
        dir.0
            .join("artifacts")
            .join(&id)
            .join("fmn_work/1/lab-completed.json"),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let c = loop {
        match Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)) {
            Ok(c) => break c,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => panic!("open: {e}"),
        }
    };
    let events = ahjo_relay_engine::Ledger::new(&path, &id).read().unwrap();
    let restart_block = events.iter().find(|e| e.kind == "run_blocked").unwrap();
    assert_eq!(
        restart_block.data["open_dispatches"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    loop {
        let p = c.run(&id).unwrap();
        if p.block_code == "dispatch_reattach_failed" {
            assert_eq!(
                p.events
                    .iter()
                    .filter(|e| e.kind == "seat_dispatch")
                    .count(),
                1
            );
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    loop {
        match c.resume(
            &id,
            ahjo_relay_model::ResumeRequest {
                mode: ahjo_relay_model::ResumeMode::Redispatch,
                ..Default::default()
            },
        ) {
            Ok(_) => break,
            Err(e) if e.code == "conflict" && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5))
            }
            Err(e) => panic!("redispatch: {e}"),
        }
    }
    wait_final(&c, &id);
    let p = c.run(&id).unwrap();
    assert_eq!(p.status, "succeeded");
    assert!(
        p.events
            .iter()
            .any(|e| e.kind == "seat_result" && e.status == "abandoned")
    );
}

#[test]
fn failed_publication_at_startup_blocks_only_the_affected_run() {
    fn git(dir: &std::path::Path, args: &[&str]) {
        let output = ahjo_testkit::git()
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let dir = Scratch::new();
    let checkout = dir.0.join("checkout");
    std::fs::create_dir(&checkout).unwrap();
    git(&checkout, &["init", "-b", "main"]);
    git(&checkout, &["config", "user.email", "test@example.invalid"]);
    git(&checkout, &["config", "user.name", "Test"]);
    std::fs::write(checkout.join("base"), "base").unwrap();
    git(&checkout, &["add", "base"]);
    git(&checkout, &["commit", "-m", "base"]);
    let settings = RunSettings {
        repositories: BTreeMap::from([("owner/repo".into(), checkout)]),
        ..Default::default()
    };
    let c = Coordinator::open(&dir.0, settings.clone(), Box::new(LabExecutor)).unwrap();
    let other = c.start_relay(request()).unwrap();
    wait_final(&c, &other);
    let mut start = request();
    start.repository = "owner/repo".into();
    let id = c.start_relay(start).unwrap();
    wait_final(&c, &id);
    drop(c);
    let path = dir.0.join("runs").join(format!("{id}.ndjson"));
    let text = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<_> = text.lines().collect();
    let cut = lines
        .iter()
        .position(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap()["type"] == "seat_dispatch"
        })
        .unwrap();
    std::fs::write(&path, lines[..=cut].join("\n") + "\n").unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let c = loop {
        match Coordinator::open(&dir.0, settings.clone(), Box::new(LabExecutor)) {
            Ok(c) => break c,
            Err(e)
                if e.to_string().contains("another coordinator") && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5))
            }
            Err(e) => panic!("open: {e}"),
        }
    };
    assert!(c.run(&other).unwrap().r#final);
    let p = c.run(&id).unwrap();
    assert_eq!(p.status, "blocked");
    assert_eq!(p.block_code, "workspace_publication_failed");
    assert!(p.resume_allowed);
    let events = ahjo_relay_engine::Ledger::new(&path, &id).read().unwrap();
    assert!(
        events
            .iter()
            .any(|event| event.kind == "card_output_pending")
    );
}

#[cfg(unix)]
#[test]
fn shutdown_deadline_covers_a_stalled_git_publication() {
    if let Some(dir) = std::env::var_os("AHJO_101_STALLED_GIT") {
        let dir = PathBuf::from(dir);
        let marker = dir.join("started");
        let release = dir.join("release");
        let checkout = dir.join("checkout");
        std::fs::create_dir_all(&checkout).unwrap();
        let git = |args: &[&str]| {
            let out = ahjo_testkit::git()
                .current_dir(&checkout)
                .args(args)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        git(&["init", "-b", "main"]);
        git(&["config", "user.email", "test@example.invalid"]);
        git(&["config", "user.name", "Test"]);
        std::fs::write(checkout.join("base"), "base").unwrap();
        git(&["add", "base"]);
        git(&["commit", "-m", "base"]);
        let root = Scratch::new();
        let settings = RunSettings {
            repositories: BTreeMap::from([("owner/repo".into(), checkout)]),
            ..Default::default()
        };
        let c = Coordinator::open(&root.0, settings.clone(), Box::new(LabExecutor)).unwrap();
        let mut start = request();
        start.repository = "owner/repo".into();
        let id = c.start_relay(start).unwrap();
        let deadline = Instant::now() + Duration::from_secs(60);
        while !marker.exists() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let begin = Instant::now();
        assert_eq!(
            c.shutdown(begin + Duration::from_millis(100))
                .unwrap_err()
                .code,
            "timed_out"
        );
        assert!(begin.elapsed() < Duration::from_secs(2));
        drop(c);
        assert!(Coordinator::open(&root.0, settings.clone(), Box::new(LabExecutor)).is_err());
        std::fs::write(release, "release").unwrap();
        loop {
            match Coordinator::open(&root.0, settings.clone(), Box::new(LabExecutor)) {
                Ok(c) => {
                    assert!(shutdown_block_taken_up_by_restart(&root.0, &id));
                    wait_final(&c, &id);
                    break;
                }
                Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
                Err(e) => panic!("open: {e}"),
            }
        }
        return;
    }
    let mut random = [0; 8];
    getrandom::fill(&mut random).unwrap();
    let dir = std::env::temp_dir().join(format!(
        "ahjo-101-stalled-git-{}",
        u64::from_ne_bytes(random)
    ));
    std::fs::create_dir(&dir).unwrap();
    let script = dir.join("git");
    ahjo_testkit::tmux::write_script(
        &script,
        "#!/bin/sh\nif [ \"$1\" = rev-list ]; then touch \"$AHJO_101_STALLED_GIT/started\"; while [ ! -e \"$AHJO_101_STALLED_GIT/release\" ]; do sleep 0.02; done; fi\nexec /usr/bin/git \"$@\"\n",
    );
    let path = std::env::join_paths(
        std::iter::once(dir.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "shutdown_deadline_covers_a_stalled_git_publication",
            "--nocapture",
        ])
        .env("AHJO_101_STALLED_GIT", &dir)
        .env("PATH", path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let timed_out = child.try_wait().unwrap().is_none();
    if timed_out {
        std::fs::write(dir.join("release"), "release").unwrap();
        let _ = child.kill();
    }
    let output = child.wait_with_output().unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(
        !timed_out && output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn interrupted_dispatch_reattaches_completed_lab_evidence() {
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c.start_relay(request()).unwrap();
    wait_final(&c, &id);
    drop(c);
    let path = dir.0.join("runs").join(format!("{id}.ndjson"));
    let text = std::fs::read_to_string(&path).unwrap();
    let cut = text
        .lines()
        .position(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap()["type"] == "seat_dispatch"
        })
        .unwrap();
    std::fs::write(
        &path,
        text.lines().take(cut + 1).collect::<Vec<_>>().join("\n") + "\n",
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let c = loop {
        match Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)) {
            Ok(c) => break c,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => panic!("open: {e}"),
        }
    };
    assert!(resumed_after_restart(&dir.0, &id));
    wait_final(&c, &id);
    let p = c.run(&id).unwrap();
    assert_eq!(p.status, "succeeded");
    assert_eq!(
        p.events
            .iter()
            .filter(|e| e.kind == "seat_dispatch")
            .count(),
        1
    );
}

#[test]
fn missing_evidence_blocks_until_explicit_redispatch() {
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c.start_relay(request()).unwrap();
    wait_final(&c, &id);
    drop(c);
    let path = dir.0.join("runs").join(format!("{id}.ndjson"));
    let text = std::fs::read_to_string(&path).unwrap();
    let dispatch = text
        .lines()
        .position(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap()["type"] == "seat_dispatch"
        })
        .unwrap();
    std::fs::write(
        &path,
        text.lines()
            .take(dispatch + 1)
            .collect::<Vec<_>>()
            .join("\n")
            + "\n",
    )
    .unwrap();
    let evidence = dir
        .0
        .join("artifacts")
        .join(&id)
        .join("fmn_work/1/lab-completed.json");
    std::fs::remove_file(evidence).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let c = loop {
        match Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)) {
            Ok(c) => break c,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => panic!("open: {e}"),
        }
    };
    loop {
        let p = c.run(&id).unwrap();
        if p.block_code == "dispatch_reattach_failed" {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    loop {
        match c.resume(
            &id,
            ahjo_relay_model::ResumeRequest {
                mode: ahjo_relay_model::ResumeMode::Redispatch,
                ..Default::default()
            },
        ) {
            Ok(_) => break,
            Err(e) if e.code == "conflict" && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(5))
            }
            Err(e) => panic!("resume: {e}"),
        }
    }
    wait_final(&c, &id);
    let p = c.run(&id).unwrap();
    assert_eq!(p.status, "succeeded");
    assert!(
        p.events
            .iter()
            .any(|e| e.kind == "seat_result" && e.status == "abandoned")
    );
    assert_eq!(
        p.events
            .iter()
            .filter(|e| e.kind == "seat_dispatch")
            .count(),
        2
    );
}

#[test]
fn shutdown_fences_work_and_leaves_active_run_resumable() {
    let dir = Scratch::new();
    let path = dir.0.join("relays/hello.relay.toml");
    let relay = std::fs::read_to_string(&path).unwrap().replace(
        "Return a short result",
        "archon-lab-issue:10s Return a short result",
    );
    std::fs::write(path, relay).unwrap();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c.start_relay(request()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while !c
        .run(&id)
        .unwrap()
        .events
        .iter()
        .any(|e| e.kind == "card_started" && e.card_id == "fmn_work")
    {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let start = Instant::now();
    c.shutdown(start + Duration::from_secs(8)).unwrap();
    assert!(start.elapsed() < Duration::from_secs(8));
    let p = c.run(&id).unwrap();
    assert_eq!(p.status, "blocked");
    assert!(p.resume_allowed);
    assert!(c.start_relay(request()).is_err());
}

#[test]
fn shutdown_timeout_keeps_the_writer_lock_until_worker_exits() {
    struct Stubborn(Arc<AtomicUsize>);
    impl Executor for Stubborn {
        fn execute_step(
            &self,
            _: StepExecution,
            _: ExecutionSink,
        ) -> Result<StepResult, ahjo_relay_engine::Error> {
            {
                self.0.store(1, Ordering::Release);
                std::thread::sleep(Duration::from_millis(400));
                Err("stopped".into())
            }
            .map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
        }
    }
    let dir = Scratch::new();
    let started = Arc::new(AtomicUsize::new(0));
    let c = Coordinator::open(
        &dir.0,
        RunSettings::default(),
        Box::new(Stubborn(started.clone())),
    )
    .unwrap();
    let id = c.start_relay(request()).unwrap();
    let timeout = Instant::now() + Duration::from_secs(60);
    while started.load(Ordering::Acquire) == 0 {
        assert!(Instant::now() < timeout);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        c.shutdown(Instant::now() + Duration::from_millis(50))
            .unwrap_err()
            .code,
        "timed_out"
    );
    drop(c);
    assert!(Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).is_err());
    let c = loop {
        match Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)) {
            Ok(c) => break c,
            Err(_) if Instant::now() < timeout => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => panic!("open: {e}"),
        }
    };
    assert!(shutdown_block_taken_up_by_restart(&dir.0, &id));
    wait_final(&c, &id);
}

#[test]
fn detached_seat_is_ended_before_a_new_attempt() {
    struct Seats(Arc<std::sync::Mutex<Vec<String>>>);
    impl Executor for Seats {
        fn execute_step(
            &self,
            req: StepExecution,
            sink: ExecutionSink,
        ) -> Result<StepResult, ahjo_relay_engine::Error> {
            LabExecutor
                .execute_step(req, sink)
                .map_err(|error| error.message)
                .map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
        }
        fn end_left_seat(
            &self,
            seat: ahjo_relay_engine::LeftSeat,
        ) -> Result<String, ahjo_relay_engine::Error> {
            {
                assert_eq!(seat.identity["session_id"], "$owned");
                self.0.lock().unwrap().push(seat.cause);
                Ok("ended".into())
            }
            .map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
        }
    }
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c.start_relay(request()).unwrap();
    wait_final(&c, &id);
    drop(c);
    let path = dir.0.join("runs").join(format!("{id}.ndjson"));
    let text = std::fs::read_to_string(&path).unwrap();
    let cut = text
        .lines()
        .position(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap()["type"] == "card_started"
                && line.contains("fmn_work")
        })
        .unwrap();
    std::fs::write(
        &path,
        text.lines().take(cut + 1).collect::<Vec<_>>().join("\n") + "\n",
    )
    .unwrap();
    let ledger = ahjo_relay_engine::Ledger::new(&path, &id);
    for (kind, data) in [
        (
            "seat_created",
            serde_json::json!({"session_name":"scratch-seat","session_id":"$owned"}),
        ),
        (
            "seat_cleanup",
            serde_json::json!({"session_name":"scratch-seat","outcome":"left_shutdown"}),
        ),
    ] {
        ledger
            .append(ahjo_relay_engine::RunEvent {
                kind: kind.into(),
                timestamp: "2026-01-01T00:00:00Z".into(),
                card_id: "fmn_work".into(),
                seat_id: "seat_work".into(),
                data: data.as_object().unwrap().clone(),
                ..Default::default()
            })
            .unwrap();
    }
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let deadline = Instant::now() + Duration::from_secs(60);
    let c = loop {
        match Coordinator::open(
            &dir.0,
            RunSettings::default(),
            Box::new(Seats(calls.clone())),
        ) {
            Ok(c) => break c,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => panic!("open: {e}"),
        }
    };
    wait_final(&c, &id);
    assert_eq!(*calls.lock().unwrap(), ["new_attempt"]);
}

#[test]
fn aborting_a_blocked_run_ends_the_detached_seat() {
    struct Seats(Arc<std::sync::Mutex<Vec<String>>>);
    impl Executor for Seats {
        fn execute_step(
            &self,
            req: StepExecution,
            sink: ExecutionSink,
        ) -> Result<StepResult, ahjo_relay_engine::Error> {
            LabExecutor
                .execute_step(req, sink)
                .map_err(|error| error.message)
                .map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
        }
        fn end_left_seat(
            &self,
            seat: ahjo_relay_engine::LeftSeat,
        ) -> Result<String, ahjo_relay_engine::Error> {
            {
                self.0.lock().unwrap().push(seat.cause);
                Ok("ended".into())
            }
            .map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
        }
    }
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c.start_relay(request()).unwrap();
    wait_final(&c, &id);
    drop(c);
    let path = dir.0.join("runs").join(format!("{id}.ndjson"));
    let text = std::fs::read_to_string(&path).unwrap();
    let cut = text
        .lines()
        .position(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap()["type"] == "card_started"
                && line.contains("fmn_work")
        })
        .unwrap();
    std::fs::write(
        &path,
        text.lines().take(cut + 1).collect::<Vec<_>>().join("\n") + "\n",
    )
    .unwrap();
    let ledger = ahjo_relay_engine::Ledger::new(&path, &id);
    for (kind, data) in [
        (
            "seat_created",
            serde_json::json!({"session_name":"scratch-seat","session_id":"$owned"}),
        ),
        (
            "seat_cleanup",
            serde_json::json!({"session_name":"scratch-seat","outcome":"left_shutdown"}),
        ),
        // Blocked before the restart, so the restart leaves it blocked. A
        // run cut mid-step is resumed on restart, and its new attempt would
        // race the abort below to end the seat.
        (
            "run_blocked",
            serde_json::json!({"code":"seat_gone","reason":"The step's terminal closed","blocked_card_id":"fmn_work","resume_allowed":true,"resume_policy":"explicit"}),
        ),
    ] {
        ledger
            .append(ahjo_relay_engine::RunEvent {
                kind: kind.into(),
                timestamp: "2026-01-01T00:00:00Z".into(),
                card_id: "fmn_work".into(),
                seat_id: "seat_work".into(),
                data: data.as_object().unwrap().clone(),
                ..Default::default()
            })
            .unwrap();
    }
    let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
    let deadline = Instant::now() + Duration::from_secs(60);
    let c = loop {
        match Coordinator::open(
            &dir.0,
            RunSettings::default(),
            Box::new(Seats(calls.clone())),
        ) {
            Ok(c) => break c,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => panic!("open: {e}"),
        }
    };
    let p = c.abort(&id, "user", "stop").unwrap();
    assert_eq!(p.status, "canceled");
    assert_eq!(*calls.lock().unwrap(), ["run_final"]);
    assert!(
        p.events
            .iter()
            .any(|e| e.kind == "seat_cleanup" && e.outcome == "ended")
    );
}

#[test]
fn restart_at_each_ledger_cut_reaches_the_same_output() {
    use std::sync::Mutex;
    type Artifacts = Vec<(String, Vec<u8>)>;
    struct CutLab(Arc<Mutex<Vec<Artifacts>>>);
    impl Executor for CutLab {
        fn execute_step(
            &self,
            req: StepExecution,
            sink: ExecutionSink,
        ) -> Result<StepResult, ahjo_relay_engine::Error> {
            (|| -> Result<StepResult, String> {
            let seat = &req.step.seats[0];
            let dispatch = format!("dsp_{}_{}_{}", req.run_id, seat.id, req.attempt);
            std::fs::create_dir_all(&req.artifact_dir).map_err(|e| e.to_string())?;
            std::fs::write(req.artifact_dir.join("brief.md"), b"brief")
                .map_err(|e| e.to_string())?;
            let snapshot = || -> Result<Artifacts, String> {
                std::fs::read_dir(&req.artifact_dir)
                    .map_err(|e| e.to_string())?
                    .map(|entry| {
                        let entry = entry.map_err(|e| e.to_string())?;
                        Ok((
                            entry.file_name().to_string_lossy().into_owned(),
                            std::fs::read(entry.path()).map_err(|e| e.to_string())?,
                        ))
                    })
                    .collect()
            };
            sink.emit(ahjo_relay_engine::ExecutionEvent { kind:"seat_dispatch".into(), seat_id:seat.id.clone(), data:serde_json::json!({"dispatch_id":dispatch,"card_id":req.step.id,"seat_id":seat.id}).as_object().unwrap().clone() }).map_err(|error| error.message)?;
            self.0.lock().unwrap().push(snapshot()?);
            let result = StepResult {
                status: "done".into(),
                text: "stable output".into(),
                outputs: req
                    .step
                    .outputs
                    .iter()
                    .map(|port| (port.id.clone(), serde_json::json!({"text":"stable output"})))
                    .collect(),
            };
            std::fs::write(
                req.artifact_dir.join("lab-completed.json"),
                serde_json::to_vec(&result).unwrap(),
            )
            .map_err(|e| e.to_string())?;
            sink.emit(ahjo_relay_engine::ExecutionEvent { kind:"seat_result".into(), seat_id:seat.id.clone(), data:serde_json::json!({"dispatch_id":dispatch,"status":"ok","sentinel":{"run_id":req.run_id}}).as_object().unwrap().clone() }).map_err(|error| error.message)?;
            self.0.lock().unwrap().push(snapshot()?);
            Ok(result)
         })().map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
        }
        fn reattach(
            &self,
            dispatch: ahjo_relay_engine::OpenDispatch,
        ) -> Result<StepResult, ahjo_relay_engine::Error> {
            LabExecutor
                .reattach(dispatch)
                .map_err(|error| error.message)
                .map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
        }
        fn recover_completed(
            &self,
            dispatch: ahjo_relay_engine::OpenDispatch,
        ) -> Option<StepResult> {
            LabExecutor.recover_completed(dispatch)
        }
    }
    let original = Scratch::new();
    let snapshots = Arc::new(Mutex::new(Vec::new()));
    let c = Coordinator::open(
        &original.0,
        RunSettings::default(),
        Box::new(CutLab(snapshots.clone())),
    )
    .unwrap();
    let id = c.start_relay(request()).unwrap();
    wait_final(&c, &id);
    drop(c);
    let source = original.0.join("runs");
    let ledger = std::fs::read_to_string(source.join(format!("{id}.ndjson"))).unwrap();
    let lines: Vec<_> = ledger.lines().collect();
    let index = |kind: &str| {
        lines
            .iter()
            .position(|line| {
                serde_json::from_str::<serde_json::Value>(line).unwrap()["type"] == kind
            })
            .unwrap()
    };
    let dispatch = index("seat_dispatch");
    let result = index("seat_result");
    let started = lines
        .iter()
        .position(|line| {
            serde_json::from_str::<serde_json::Value>(line).is_ok_and(|event| {
                event["type"] == "card_started" && event["card_id"] == "fmn_work"
            })
        })
        .unwrap();
    let captured = snapshots.lock().unwrap().clone();
    assert_eq!(captured.len(), 2);
    for cut in 1..lines.len() {
        let scratch = Scratch::new();
        let runs = scratch.0.join("runs");
        std::fs::create_dir_all(&runs).unwrap();
        for suffix in ["snapshot.toml", "bindings.toml"] {
            std::fs::copy(
                source.join(format!("{id}.{suffix}")),
                runs.join(format!("{id}.{suffix}")),
            )
            .unwrap();
        }
        if cut > dispatch {
            let target = scratch.0.join("artifacts").join(&id).join("fmn_work/1");
            std::fs::create_dir_all(&target).unwrap();
            for (name, bytes) in &captured[usize::from(cut > result)] {
                std::fs::write(target.join(name), bytes).unwrap();
            }
        }
        std::fs::write(
            runs.join(format!("{id}.ndjson")),
            lines[..cut].join("\n") + "\n",
        )
        .unwrap();
        let c = Coordinator::open(
            &scratch.0,
            RunSettings::default(),
            Box::new(CutLab(Arc::new(Mutex::new(Vec::new())))),
        )
        .unwrap();
        assert!(resumed_after_restart(&scratch.0, &id), "cut {cut}");
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let p = c.run(&id).unwrap();
            if p.r#final {
                assert_eq!(p.status, "succeeded", "cut {cut}");
                break;
            }
            if p.block_code == "dispatch_reattach_failed" {
                match c.resume(
                    &id,
                    ahjo_relay_model::ResumeRequest {
                        mode: ahjo_relay_model::ResumeMode::Redispatch,
                        ..Default::default()
                    },
                ) {
                    Ok(_) => {}
                    Err(e) if e.code == "conflict" => {}
                    Err(e) => panic!("resume: {e}"),
                }
            }
            assert!(Instant::now() < deadline, "cut {cut}");
            std::thread::sleep(Duration::from_millis(5));
        }
        let events = ahjo_relay_engine::Ledger::new(runs.join(format!("{id}.ndjson")), &id)
            .read()
            .unwrap();
        let outputs: Vec<_> = events
            .iter()
            .filter(|event| event.kind == "card_output")
            .map(|event| {
                (
                    event.card_id.as_str(),
                    event.data.get("status"),
                    event.data.get("text"),
                    event.data.get("outputs"),
                )
            })
            .collect();
        let baseline: Vec<serde_json::Value> = lines
            .iter()
            .filter_map(|line| {
                let event: serde_json::Value = serde_json::from_str(line).unwrap();
                (event["type"] == "card_output").then_some(event)
            })
            .collect();
        assert_eq!(outputs.len(), baseline.len(), "cut {cut}");
        for (actual, expected) in outputs.iter().zip(&baseline) {
            assert_eq!(actual.0, expected["card_id"].as_str().unwrap());
            assert_eq!(actual.1, expected["data"].get("status"));
            assert_eq!(actual.2, expected["data"].get("text"));
            assert_eq!(actual.3, expected["data"].get("outputs"));
        }
        let dispatches: Vec<_> = events
            .iter()
            .filter(|event| event.kind == "seat_dispatch")
            .map(|event| {
                (
                    event.card_id.clone(),
                    event.seat_id.clone(),
                    event.attempt,
                    event.data["dispatch_id"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        let attempts = if cut == dispatch + 1 {
            vec![1, 2]
        } else if cut > started && cut <= dispatch {
            vec![2]
        } else {
            vec![1]
        };
        let expected_dispatches: Vec<_> = attempts
            .into_iter()
            .map(|attempt| {
                (
                    "fmn_work".to_owned(),
                    "seat_work".to_owned(),
                    attempt,
                    format!("dsp_{id}_seat_work_{attempt}"),
                )
            })
            .collect();
        assert_eq!(dispatches, expected_dispatches, "cut {cut}");
        assert_eq!(events.last().unwrap().kind, "run_succeeded");
    }
}

#[test]
fn restart_between_steps_matches_archon_lab() {
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c.start_relay(request()).unwrap();
    wait_final(&c, &id);
    drop(c);
    let path = dir.0.join("runs").join(format!("{id}.ndjson"));
    let text = std::fs::read_to_string(&path).unwrap();
    let cut = text
        .lines()
        .position(|line| {
            serde_json::from_str::<serde_json::Value>(line)
                .is_ok_and(|e| e["type"] == "card_output" && e["card_id"] == "inp_hello")
        })
        .unwrap();
    std::fs::write(
        &path,
        text.lines().take(cut + 1).collect::<Vec<_>>().join("\n") + "\n",
    )
    .unwrap();
    std::fs::remove_dir_all(dir.0.join("artifacts").join(&id)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let c = loop {
        match Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)) {
            Ok(c) => break c,
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
            Err(e) => panic!("open: {e}"),
        }
    };
    wait_final(&c, &id);
    let actual: Vec<serde_json::Value> = std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|line| {
            let event: serde_json::Value = serde_json::from_str(line).unwrap();
            let mut normalized = serde_json::Map::new();
            for key in ["type", "card_id", "gate_id", "seat_id", "attempt"] {
                if let Some(value) = event.get(key) {
                    normalized.insert(key.into(), value.clone());
                }
            }
            for key in ["status", "verdict", "outcome", "code"] {
                if let Some(value) = event["data"].get(key) {
                    normalized.insert(key.into(), value.clone());
                }
            }
            normalized.into()
        })
        .collect();
    let expected: Vec<serde_json::Value> =
        include_str!("parity/runs/archon-ledgers/restart-between-steps.ndjson")
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
    assert_eq!(actual, expected);
}
#[test]
fn lab_run_completes_with_archon_sequence_and_lock_excludes_other_owners() {
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    assert!(Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).is_err());
    let id = c.start_relay(request()).unwrap();
    wait_final(&c, &id);
    let p = c.run(&id).unwrap();
    assert_eq!(p.status, "succeeded");
    assert_eq!(
        std::fs::read_to_string(dir.0.join("runs").join(format!("{id}.snapshot.toml"))).unwrap(),
        include_str!("parity/runs/relays/solo-lab.relay.toml")
    );
    assert_eq!(
        p.events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(),
        [
            "run_started",
            "card_started",
            "card_output",
            "card_started",
            "seat_dispatch",
            "seat_result",
            "card_output",
            "run_succeeded"
        ]
    );
    let events =
        ahjo_relay_engine::Ledger::new(dir.0.join("runs").join(format!("{id}.ndjson")), &id)
            .read()
            .unwrap();
    let dispatch = events
        .iter()
        .find(|event| event.kind == "seat_dispatch")
        .unwrap();
    assert_eq!(dispatch.data["agent"], "builder");
    let brief = std::path::Path::new(dispatch.data["brief_path"].as_str().unwrap());
    let brief_text = std::fs::read_to_string(brief).unwrap();
    // Laid out as a seat's brief is, it reads back in the same parts.
    let parts = ahjo_relay_model::brief_parts(&brief_text);
    let part = |part| {
        parts
            .iter()
            .filter(|p| p.part == part)
            .map(|p| p.text.as_str())
            .collect::<String>()
    };
    assert!(
        part(ahjo_relay_model::Part::Inputs).contains("\nhello"),
        "{brief_text}"
    );
    assert!(
        part(ahjo_relay_model::Part::Instructions).contains("Implements scoped changes"),
        "{brief_text}"
    );
    assert_eq!(dispatch.data["recorded_before_send"], true);
    assert_eq!(c.list(None, false).unwrap()[0].number, 1);
}
struct Waiter(Arc<AtomicUsize>);
impl Executor for Waiter {
    fn execute_step(
        &self,
        r: StepExecution,
        _events: ExecutionSink,
    ) -> Result<StepResult, ahjo_relay_engine::Error> {
        {
            self.0.fetch_add(1, Ordering::SeqCst);
            while !r.canceled.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_millis(2));
            }
            self.0.fetch_sub(1, Ordering::SeqCst);
            Err("canceled".into())
        }
        .map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
    }
}
#[test]
fn two_runs_overlap_and_abort_waits_for_executor() {
    let dir = Scratch::new();
    let active = Arc::new(AtomicUsize::new(0));
    let c = Coordinator::open(
        &dir.0,
        RunSettings::default(),
        Box::new(Waiter(active.clone())),
    )
    .unwrap();
    let a = c.start_relay(request()).unwrap();
    let b = c.start_relay(request()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while active.load(Ordering::SeqCst) < 2 {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let p = c.abort(&a, "user", "stop").unwrap();
    assert_eq!(p.status, "canceled");
    assert_eq!(p.ended_by, "user");
    assert_eq!(active.load(Ordering::SeqCst), 1);
    c.abort(&b, "user", "stop").unwrap();
    assert_eq!(active.load(Ordering::SeqCst), 0);
}

#[test]
fn lab_work_duration_can_be_aborted_without_a_result_event() {
    let dir = Scratch::new();
    let path = dir.0.join("relays/hello.relay.toml");
    let raw = std::fs::read_to_string(&path).unwrap().replace(
        "Return a short result using the supplied output contract.",
        "archon-lab-issue: 10s",
    );
    std::fs::write(path, raw).unwrap();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c.start_relay(request()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        if c.run(&id)
            .unwrap()
            .events
            .iter()
            .any(|e| e.kind == "card_started" && e.card_id == "fmn_work")
        {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(5));
    }
    let p = c.abort(&id, "user", "stop").unwrap();
    assert_eq!(p.status, "canceled");
    assert!(
        !p.events
            .iter()
            .any(|e| e.kind == "seat_result" || e.kind == "run_failed" || e.kind == "run_blocked")
    );
}

#[test]
fn rejected_admission_allocates_nothing_and_stale_revision_conflicts() {
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let mut req = request();
    req.inputs.clear();
    assert!(matches!(
        c.start_relay(req),
        Err(ahjo_relay_engine::AdmissionFailure::Findings(_))
    ));
    assert_eq!(std::fs::read_dir(dir.0.join("runs")).unwrap().count(), 0);
    assert!(!dir.0.join("workspaces").exists());
    let mut req = request();
    req.expected_rev = 2;
    assert!(matches!(
        c.start_relay(req),
        Err(ahjo_relay_engine::AdmissionFailure::Conflict)
    ));
    let mut req = request();
    req.context_paths.push("relative-context".into());
    assert!(matches!(
        c.start_relay(req),
        Err(ahjo_relay_engine::AdmissionFailure::Invalid(_))
    ));
    let mut req = request();
    req.issue = "bad owner/repo#1".into();
    assert!(matches!(
        c.start_relay(req),
        Err(ahjo_relay_engine::AdmissionFailure::Invalid(_))
    ));
    // A bare Bead id names no store: the node resolves it before admission.
    let mut req = request();
    req.issue = "ctx-12".into();
    assert!(matches!(
        c.start_relay(req),
        Err(ahjo_relay_engine::AdmissionFailure::Invalid(_))
    ));
    assert_eq!(std::fs::read_dir(dir.0.join("runs")).unwrap().count(), 0);
}
#[test]
fn a_step_placed_elsewhere_needs_a_repository_and_a_well_formed_node() {
    let dir = Scratch::new();
    let relay = dir.0.join("relays/hello.relay.toml");
    let source = std::fs::read_to_string(&relay).unwrap();
    let set_node = |node: &str| {
        let text = source.replacen(
            "id = \"fmn_work\"",
            &format!("id = \"fmn_work\"\nnode = \"{node}\""),
            1,
        );
        std::fs::write(&relay, text).unwrap();
    };
    let settings = RunSettings {
        environment: "here/wsl".into(),
        ..Default::default()
    };
    let c = Coordinator::open(&dir.0, settings, Box::new(LabExecutor)).unwrap();
    let refused = |code: ahjo_relay_model::Code| {
        matches!(c.start_relay(request()), Err(ahjo_relay_engine::AdmissionFailure::Findings(f))
            if f.iter().any(|x| x.code == code && x.card_id == "fmn_work"))
    };
    set_node("elsewhere");
    assert!(refused(ahjo_relay_model::Code::UnknownNode));
    set_node("elsewhere/windows");
    assert!(refused(ahjo_relay_model::Code::PlacementWithoutRepository));
    // A device missing from a fleet the node knows whole is refused; names
    // compare exactly, as placement finds the step's node.
    let with_devices = |devices: &[&str]| {
        let mut req = request();
        req.known_machines = Some(devices.iter().map(|d| d.to_string()).collect());
        match c.start_relay(req) {
            Err(ahjo_relay_engine::AdmissionFailure::Findings(f)) => f
                .iter()
                .filter(|x| x.card_id == "fmn_work")
                .map(|x| x.code)
                .collect::<Vec<_>>(),
            other => panic!("admitted: {other:?}"),
        }
    };
    assert_eq!(
        with_devices(&["here", "Other"]),
        [ahjo_relay_model::Code::UnknownNode]
    );
    assert_eq!(
        with_devices(&["here", "Elsewhere"]),
        [ahjo_relay_model::Code::UnknownNode]
    );
    assert_eq!(
        with_devices(&["here", "elsewhere"]),
        [ahjo_relay_model::Code::PlacementWithoutRepository]
    );
    assert_eq!(std::fs::read_dir(dir.0.join("runs")).unwrap().count(), 0);
    // The coordinator's own environment is not a placement.
    set_node("here/wsl");
    let id = c.start_relay(request()).unwrap();
    wait_final(&c, &id);
    assert_eq!(c.run(&id).unwrap().status, "succeeded");
}
#[test]
fn selected_step_runs_without_replaying_the_input_card() {
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let mut req = request();
    req.input_card_id.clear();
    req.step_id = "fmn_work".into();
    let id = c.start_step(req).unwrap();
    wait_final(&c, &id);
    let p = c.run(&id).unwrap();
    assert_eq!(p.status, "succeeded");
    assert!(!p.events.iter().any(|e| e.card_id == "inp_hello"));
}

#[test]
fn a_schema_two_frozen_relay_and_selected_step_run_replay_after_upgrade() {
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let mut req = request();
    req.input_card_id.clear();
    req.step_id = "fmn_work".into();
    let id = c.start_step(req).unwrap();
    wait_final(&c, &id);
    let before = c.run(&id).unwrap();
    let relay = c.frozen_relay(&id).unwrap();
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
    drop(c);
    let state_lock = dir.lock_state();

    let runs = dir.0.join("runs");
    let snapshot = runs.join(format!("{id}.snapshot.toml"));
    let canonical = std::fs::read_to_string(&snapshot).unwrap();
    let old = canonical
        .replace("schema = 9", "schema = 2")
        .replace("[[step.seat]]", "[[step.slot]]")
        .replace("\nagent = ", "\nagent_id = ")
        .replace("[[step", "[[formation")
        .replace("[step.", "[formation.")
        .replace("\nformation = ", "\ntype = ");
    std::fs::write(&snapshot, old).unwrap();

    let binding_path = runs.join(format!("{id}.bindings.toml"));
    let bindings = std::fs::read_to_string(&binding_path).unwrap();
    let old_bindings = bindings
        .replace("schema = 7", "schema = 4")
        .replace("step_id = ", "node_id = ")
        .replace("seat_id = ", "slot_id = ")
        .replace("agent = ", "agent_id = ");
    assert!(old_bindings.contains("slot_id = "));
    assert!(old_bindings.contains("agent_id = "));
    std::fs::write(&binding_path, old_bindings).unwrap();

    let ledger_path = runs.join(format!("{id}.ndjson"));
    let mut legacy = String::new();
    let mut changed = false;
    for line in std::fs::read_to_string(&ledger_path).unwrap().lines() {
        let mut event: serde_json::Value = serde_json::from_str(line).unwrap();
        if event["type"] == "run_started" {
            let data = event["data"].as_object_mut().unwrap();
            assert_eq!(data.remove("step_id").unwrap(), "fmn_work");
            data.insert("formation_id".into(), "fmn_work".into());
            changed = true;
        } else if event["type"] == "card_started" && event["data"]["card_kind"] == "step" {
            event["data"].as_object_mut().unwrap().remove("card_kind");
            event["data"]["node_kind"] = "formation".into();
        }
        if let Some(kind) = match event["type"].as_str() {
            Some("card_started") => Some("node_started"),
            Some("card_output") => Some("node_output"),
            _ => None,
        } {
            event["type"] = kind.into();
        }
        let event_fields = event.as_object_mut().unwrap();
        if let Some(card_id) = event_fields.remove("card_id") {
            event_fields.insert("node_id".into(), card_id);
        }
        if let Some(seat_id) = event_fields.remove("seat_id") {
            event_fields.insert("slot_id".into(), seat_id);
        }
        if let Some(kind) = match event["type"].as_str() {
            Some("seat_dispatch") => Some("slot_dispatch"),
            Some("seat_result") => Some("slot_result"),
            _ => None,
        } {
            event["type"] = kind.into();
            let data = event["data"].as_object_mut().unwrap();
            if let Some(step_id) = data.remove("step_id") {
                data.insert("node_id".into(), step_id);
            }
            if let Some(seat_id) = data.remove("seat_id") {
                data.insert("slot_id".into(), seat_id);
            }
            if let Some(agent) = data.remove("agent") {
                data.insert("agent_id".into(), agent);
            }
        }
        legacy.push_str(&serde_json::to_string(&event).unwrap());
        legacy.push('\n');
    }
    assert!(changed);
    // A ledger from before its schema was written says none.
    std::fs::write(
        &ledger_path,
        legacy.replacen(
            &format!("\"schema\":{},", ahjo_relay_engine::LEDGER_SCHEMA),
            "",
            1,
        ),
    )
    .unwrap();

    state_lock.unlock().unwrap();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let after = c.run(&id).unwrap();
    assert_eq!(
        serde_json::to_value(after).unwrap(),
        serde_json::to_value(before).unwrap()
    );
    let migrated_relay = c.frozen_relay(&id).unwrap();
    let frozen_bindings: ahjo_relay_engine::BindingsSnapshot =
        toml::from_str(&std::fs::read_to_string(binding_path).unwrap()).unwrap();
    assert_eq!(frozen_bindings.schema, 7);
    let original = &relay.steps[0].seats[0];
    let migrated = &migrated_relay.steps[0].seats[0];
    let binding = frozen_bindings
        .binding(&migrated_relay, &id, "inp_hello", "fmn_work", migrated)
        .unwrap();
    assert_eq!(migrated.id, original.id);
    assert_eq!(binding.harness, original.harness.as_str());
    assert_eq!(binding.model, original.model);
    assert_eq!(binding.effort, original.effort.as_str());
    assert!(
        std::fs::read_to_string(&snapshot)
            .unwrap()
            .contains("schema = 9")
    );
    let ledger = ahjo_relay_engine::Ledger::new(&ledger_path, &id)
        .read()
        .unwrap();
    assert_eq!(ledger[0].data["step_id"], "fmn_work");
    assert!(!ledger[0].data.contains_key("formation_id"));
}

#[test]
fn a_run_recorded_with_human_words_is_upgraded_once_when_the_coordinator_opens() {
    let dir = Scratch::new();
    let path = dir.0.join("relays/hello.relay.toml");
    let relay = std::fs::read_to_string(&path).unwrap()
        .replace("[[end]]", "[[gate]]\nid = \"gate_review\"\ntitle = \"Review\"\nkinds = [\"user\"]\n\n[[end]]")
        .replace("to = \"end_done:in\"", "to = \"gate_review:in\"\n\n[[wire]]\nid = \"edge_pass\"\nfrom = \"gate_review:pass\"\nto = \"end_done:in\"");
    let relay = format!(
        "{relay}\n[[end]]\nid = \"end_rejected\"\ntitle = \"Rejected\"\noutcome = \"rejected\"\n\n[[wire]]\nid = \"edge_fail\"\nfrom = \"gate_review:fail\"\nto = \"end_rejected:in\"\n"
    );
    std::fs::write(path, relay).unwrap();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c.start_relay_as_old_node(request()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while c.run(&id).unwrap().status != "waiting_user" {
        assert!(Instant::now() < deadline, "the run never reached its gate");
        std::thread::sleep(Duration::from_millis(5));
    }
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
    let before = c.run(&id).unwrap();
    drop(c);
    let state_lock = dir.lock_state();

    let runs = dir.0.join("runs");
    let ledger_path = runs.join(format!("{id}.ndjson"));
    let ledger = std::fs::read_to_string(&ledger_path).unwrap();
    assert!(ledger.contains("\"user_input_requested\""), "{ledger}");
    std::fs::write(
        &ledger_path,
        ledger
            .replace("\"user_input_requested\"", "\"human_input_requested\"")
            .replacen(
                &format!("\"schema\":{},", ahjo_relay_engine::LEDGER_SCHEMA),
                "",
                1,
            ),
    )
    .unwrap();
    let snapshot = runs.join(format!("{id}.snapshot.toml"));
    let frozen = std::fs::read_to_string(&snapshot).unwrap();
    let old = frozen.replace("schema = 9", "schema = 8").replacen(
        "[[input_card]]\n",
        "[[input_card]]\nhuman_channel = \"notify\"\n",
        1,
    );
    assert!(
        old.contains("human_channel") && old.contains("schema = 8"),
        "{old}"
    );
    std::fs::write(&snapshot, old).unwrap();

    state_lock.unlock().unwrap();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    assert_eq!(
        serde_json::to_value(c.run(&id).unwrap()).unwrap(),
        serde_json::to_value(&before).unwrap()
    );
    assert_eq!(
        c.frozen_relay(&id).unwrap().input_cards[0].user_channel,
        ahjo_relay_model::UserChannel::Notify
    );
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
    drop(c);
    let ledger = std::fs::read_to_string(&ledger_path).unwrap();
    let frozen = std::fs::read_to_string(&snapshot).unwrap();
    assert!(!ledger.contains("human"), "{ledger}");
    assert!(ledger.contains("\"user_input_requested\""), "{ledger}");
    assert!(frozen.contains("schema = 9"), "{frozen}");
    assert!(frozen.contains("user_channel = \"notify\""), "{frozen}");
    assert!(!frozen.contains("human"), "{frozen}");

    // Opening again rewrites nothing: the upgrade has been done.
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    assert_eq!(std::fs::read_to_string(&snapshot).unwrap(), frozen);
    assert!(
        std::fs::read_to_string(&ledger_path)
            .unwrap()
            .starts_with(&ledger)
    );
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
}

#[test]
fn subscribers_receive_each_durable_projection_in_order() {
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let mut rx = c.subscribe();
    let id = c.start_relay(request()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let mut counts = Vec::new();
    loop {
        match rx.try_recv() {
            Ok(p) if p.run_id == id => {
                counts.push(p.event_count);
                if p.r#final {
                    break;
                }
            }
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::TryRecvError::Empty) => {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(e) => panic!("stream failed: {e}"),
        }
    }
    assert_eq!(counts, vec![1, 2, 3, 4, 5, 6, 7, 8]);
}

#[test]
fn oversized_frozen_role_is_rejected_before_a_run_is_recorded() {
    let dir = Scratch::new();
    std::fs::create_dir_all(dir.0.join("roles")).unwrap();
    let role = format!(
        "schema = 1\n[card]\nid = \"builder\"\nkind = \"specialist\"\nstatus = \"active\"\nsummary = \"{}\"\n",
        "x".repeat(1 << 20)
    );
    std::fs::write(dir.0.join("roles/builder.toml"), role).unwrap();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let err = c.start_relay(request()).unwrap_err();
    assert!(
        err.to_string()
            .contains("saved agent snapshot exceeds byte limit")
    );
    assert_eq!(std::fs::read_dir(dir.0.join("runs")).unwrap().count(), 0);
    assert!(!dir.0.join("workspaces").exists());
}

struct VerifyLease {
    root: PathBuf,
    recorded: Arc<std::sync::atomic::AtomicBool>,
}
impl Executor for VerifyLease {
    fn execute_step(
        &self,
        request: StepExecution,
        events: ExecutionSink,
    ) -> Result<StepResult, ahjo_relay_engine::Error> {
        (|| -> Result<StepResult, String> {
        let dispatch = ahjo_relay_engine::ExecutionEvent {
            kind: "seat_dispatch".into(),
            seat_id: request.step.seats[0].id.clone(),
            data: serde_json::json!({"dispatch_id":"dsp_test"})
                .as_object()
                .unwrap()
                .clone(),
        };
        events.emit(dispatch).map_err(|error| error.message)?;
        let ledger = ahjo_relay_engine::Ledger::new(
            self.root
                .join("runs")
                .join(format!("{}.ndjson", request.run_id)),
            &request.run_id,
        );
        let recorded = ledger
            .read()
            .map_err(|e| e.to_string())?
            .last()
            .is_some_and(|event| event.kind == "seat_dispatch");
        self.recorded.store(recorded, Ordering::Release);
        events.emit(ahjo_relay_engine::ExecutionEvent { kind:"seat_result".into(),seat_id:request.step.seats[0].id.clone(),data:serde_json::json!({"dispatch_id":"dsp_test","sentinel":{"run_id":request.run_id,"status":"ok"}}).as_object().unwrap().clone() }).map_err(|error| error.message)?;
        let outputs = request
            .step
            .outputs
            .iter()
            .map(|port| (port.id.clone(), serde_json::json!({"text":"done"})))
            .collect();
        Ok(StepResult {
            status: "done".into(),
            text: "done".into(),
            outputs,
        })
     })().map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
    }
}
#[test]
fn executor_cannot_send_work_until_dispatch_is_durable() {
    let dir = Scratch::new();
    let recorded = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let executor = VerifyLease {
        root: dir.0.clone(),
        recorded: recorded.clone(),
    };
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(executor)).unwrap();
    let id = c.start_relay(request()).unwrap();
    wait_final(&c, &id);
    assert!(recorded.load(Ordering::Acquire));
}

struct MissingOutput;
impl Executor for MissingOutput {
    fn execute_step(
        &self,
        request: StepExecution,
        events: ExecutionSink,
    ) -> Result<StepResult, ahjo_relay_engine::Error> {
        (|| -> Result<StepResult, String> {
        let seat_id = request.step.seats[0].id.clone();
        events.emit(ahjo_relay_engine::ExecutionEvent {
            kind: "seat_dispatch".into(),
            seat_id: seat_id.clone(),
            data: serde_json::json!({"dispatch_id":"dsp_missing_output"})
                .as_object()
                .unwrap()
                .clone(),
        }).map_err(|error| error.message)?;
        events.emit(ahjo_relay_engine::ExecutionEvent{kind:"seat_result".into(),seat_id,data:serde_json::json!({"dispatch_id":"dsp_missing_output","sentinel":{"run_id":request.run_id,"status":"ok"}}).as_object().unwrap().clone()}).map_err(|error| error.message)?;
        Ok(StepResult {
            status: "done".into(),
            text: "incomplete".into(),
            outputs: serde_json::Map::new(),
        })
     })().map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
    }
}
#[test]
fn a_step_cannot_succeed_without_its_declared_outputs() {
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(MissingOutput)).unwrap();
    let id = c.start_relay(request()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let p = c.run(&id).unwrap();
        if p.status == "blocked" {
            assert!(!p.r#final);
            assert!(!p.events.iter().any(|e| e.kind == "run_succeeded"));
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
}
#[test]
fn a_run_that_blocks_is_told_once_with_its_relay_and_why() {
    let dir = Scratch::new();
    let told = Arc::new(std::sync::Mutex::new(Vec::new()));
    let tell = told.clone();
    let settings = RunSettings {
        on_block: Some(ahjo_relay_engine::OnBlock(Arc::new(move |run, reason| {
            tell.lock().unwrap().push((
                run.run_id.clone(),
                run.relay_slug.clone(),
                run.status.clone(),
                reason.to_owned(),
            ));
        }))),
        ..Default::default()
    };
    let c = Coordinator::open(&dir.0, settings, Box::new(MissingOutput)).unwrap();
    let id = c.start_relay(request()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while told.lock().unwrap().is_empty() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    // The worker has stopped with the block; nothing more is told.
    c.shutdown(Instant::now() + Duration::from_secs(5)).unwrap();
    let told = told.lock().unwrap();
    assert_eq!(told.len(), 1, "{told:?}");
    let (run, relay, status, reason) = &told[0];
    assert_eq!(
        (run, relay.as_str(), status.as_str()),
        (&id, "hello", "blocked")
    );
    assert!(!reason.is_empty());
}

struct UnknownDispatch;
impl Executor for UnknownDispatch {
    fn execute_step(
        &self,
        request: StepExecution,
        events: ExecutionSink,
    ) -> Result<StepResult, ahjo_relay_engine::Error> {
        (|| -> Result<StepResult, String> {
        events.emit(ahjo_relay_engine::ExecutionEvent{kind:"seat_result".into(),seat_id:request.step.seats[0].id.clone(),data:serde_json::json!({"dispatch_id":"missing","sentinel":{"run_id":request.run_id,"status":"ok"}}).as_object().unwrap().clone()}).map_err(|error| error.message)?;
        unreachable!()
     })().map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
    }
}
#[test]
fn orphan_results_are_rejected_without_recording_a_seat_result() {
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(UnknownDispatch)).unwrap();
    let id = c.start_relay(request()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let p = c.run(&id).unwrap();
        if p.status == "blocked" {
            assert!(!p.events.iter().any(|e| e.kind == "seat_result"));
            assert!(
                p.events
                    .iter()
                    .any(|e| e.kind == "error" && e.code == "unknown_dispatch")
            );
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
}

struct WrongRunSentinel;
impl Executor for WrongRunSentinel {
    fn execute_step(
        &self,
        request: StepExecution,
        events: ExecutionSink,
    ) -> Result<StepResult, ahjo_relay_engine::Error> {
        (|| -> Result<StepResult, String> {
        let seat_id = request.step.seats[0].id.clone();
        events.emit(ahjo_relay_engine::ExecutionEvent {
            kind: "seat_dispatch".into(),
            seat_id: seat_id.clone(),
            data: serde_json::json!({"dispatch_id":"dsp_wrong_run"})
                .as_object()
                .unwrap()
                .clone(),
        }).map_err(|error| error.message)?;
        events.emit(ahjo_relay_engine::ExecutionEvent{kind:"seat_result".into(),seat_id,data:serde_json::json!({"dispatch_id":"dsp_wrong_run","sentinel":{"run_id":"run_wrong","status":"ok"}}).as_object().unwrap().clone()}).map_err(|error| error.message)?;
        unreachable!()
     })().map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
    }
}
#[test]
fn completion_for_another_run_never_completes_a_dispatch() {
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(WrongRunSentinel)).unwrap();
    let id = c.start_relay(request()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let p = c.run(&id).unwrap();
        if p.status == "blocked" {
            assert!(
                p.events
                    .iter()
                    .any(|e| e.kind == "error" && e.code == "completion_sentinel_timeout")
            );
            assert!(!p.events.iter().any(|e| e.kind == "seat_result"));
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn repository_runs_isolate_commit_and_land() {
    fn git(dir: &std::path::Path, args: &[&str]) -> String {
        let out = ahjo_testkit::git()
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap().trim().to_owned()
    }
    struct WritingLab;
    impl Executor for WritingLab {
        fn execute_step(
            &self,
            req: StepExecution,
            sink: ExecutionSink,
        ) -> Result<StepResult, ahjo_relay_engine::Error> {
            (|| -> Result<StepResult, String> {
                std::fs::write(req.cwd.join(&req.step.id), &req.run_id)
                    .map_err(|e| e.to_string())?;
                LabExecutor
                    .execute_step(req, sink)
                    .map_err(|error| error.message)
            })()
            .map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
        }
    }
    let dir = Scratch::new();
    let relay_path = dir.0.join("relays/hello.relay.toml");
    let relay = std::fs::read_to_string(&relay_path).unwrap();
    let step = relay
        .split("[[step]]")
        .nth(1)
        .unwrap()
        .split("[[end]]")
        .next()
        .unwrap();
    let second = format!(
        "[[step]]{}",
        step.replace("fmn_work", "fmn_second")
            .replace("seat_work", "seat_second")
    );
    let relay = relay
        .replace("[[end]]", &format!("{second}[[end]]"))
        .replace("to = \"end_done:in\"", "to = \"fmn_second:port_in\"");
    let relay = format!(
        "{relay}\n[[wire]]\nid = \"edge_second\"\nfrom = \"fmn_second:port_out\"\nto = \"end_done:in\"\n"
    );
    std::fs::write(relay_path, relay).unwrap();
    let checkout = dir.0.join("checkout");
    std::fs::create_dir(&checkout).unwrap();
    git(&checkout, &["init", "-b", "main"]);
    git(&checkout, &["config", "user.email", "test@example.invalid"]);
    git(&checkout, &["config", "user.name", "Test"]);
    std::fs::write(checkout.join("base"), "base").unwrap();
    git(&checkout, &["add", "base"]);
    git(&checkout, &["commit", "-m", "base"]);
    let original = git(&checkout, &["rev-parse", "HEAD"]);
    let settings = RunSettings {
        repositories: BTreeMap::from([("owner/repo".into(), checkout.clone())]),
        ..Default::default()
    };
    let c = Coordinator::open(&dir.0, settings, Box::new(WritingLab)).unwrap();
    let mut req = request();
    req.repository = "missing/repo".into();
    let err = c.start_relay(req.clone()).unwrap_err();
    assert!(
        matches!(err, ahjo_relay_engine::AdmissionFailure::Findings(ref f) if f.iter().any(|x| x.code == ahjo_relay_model::Code::NoCheckout))
    );
    req.repository = "owner/repo".into();
    let a = c.start_relay(req.clone()).unwrap();
    let b = c.start_relay(req).unwrap();
    wait_final(&c, &a);
    wait_final(&c, &b);
    for id in [&a, &b] {
        let run = c.run(id).unwrap();
        assert_eq!(run.status, "succeeded");
        assert_eq!(run.cwd, dir.0.join("worktrees").join(id).to_string_lossy());
        let commits: Vec<_> = run
            .events
            .iter()
            .filter(|e| e.kind == "workspace_commit")
            .collect();
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].card_id, "fmn_work");
        assert_eq!(commits[1].card_id, "fmn_second");
        assert!(commits.iter().all(|e| e.attempt == 1));
        assert!(
            git(
                std::path::Path::new(&run.cwd),
                &["log", "-1", "--format=%s"]
            )
            .contains("fmn_second")
        );
        assert!(c.land(id, false).is_err());
    }
    assert_eq!(git(&checkout, &["rev-parse", "HEAD"]), original);
    assert_eq!(git(&checkout, &["branch", "--show-current"]), "main");
    assert!(!checkout.join("fmn_work").exists());
    git(
        &checkout,
        &[
            "merge",
            "--no-ff",
            "-m",
            "land",
            &format!("ahjo/run-{}", &a[4..12]),
        ],
    );
    c.land(&a, false).unwrap();
    c.land(&b, true).unwrap();
    for id in [&a, &b] {
        assert!(!dir.0.join("worktrees").join(id).exists());
        // A run's branch is named by its id's first eight characters.
        let branches = git(
            &checkout,
            &["branch", "--list", &format!("ahjo/run-{}", &id[4..12])],
        );
        assert!(branches.is_empty());
    }
}

#[test]
fn recovery_publishes_an_output_recorded_before_its_commit() {
    use sha2::{Digest, Sha256};
    fn git(dir: &std::path::Path, args: &[&str]) {
        let out = ahjo_testkit::git()
            .current_dir(dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    struct Writing;
    impl Executor for Writing {
        fn execute_step(
            &self,
            req: StepExecution,
            sink: ExecutionSink,
        ) -> Result<StepResult, ahjo_relay_engine::Error> {
            (|| -> Result<StepResult, String> {
                std::fs::write(req.cwd.join("turn-file"), "accepted turn")
                    .map_err(|e| e.to_string())?;
                LabExecutor
                    .execute_step(req, sink)
                    .map_err(|error| error.message)
            })()
            .map_err(|message: String| ahjo_relay_engine::Error::new("executor_error", message))
        }
    }
    let dir = Scratch::new();
    let checkout = dir.0.join("checkout");
    std::fs::create_dir(&checkout).unwrap();
    git(&checkout, &["init", "-b", "main"]);
    git(&checkout, &["config", "user.email", "test@example.invalid"]);
    git(&checkout, &["config", "user.name", "Test"]);
    std::fs::write(checkout.join("base"), "base").unwrap();
    git(&checkout, &["add", "base"]);
    git(&checkout, &["commit", "-m", "base"]);
    let settings = RunSettings {
        repositories: BTreeMap::from([("owner/repo".into(), checkout)]),
        ..Default::default()
    };
    let c = Coordinator::open(&dir.0, settings.clone(), Box::new(Writing)).unwrap();
    let mut start = request();
    start.repository = "owner/repo".into();
    let id = c.start_relay(start).unwrap();
    wait_final(&c, &id);
    drop(c);
    let path = dir.0.join("runs").join(format!("{id}.ndjson"));
    let text = std::fs::read_to_string(&path).unwrap();
    let events: Vec<serde_json::Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let output = events
        .iter()
        .position(|e| e["type"] == "card_output_pending" && e["card_id"] == "fmn_work")
        .unwrap();
    std::fs::write(
        &path,
        text.lines().take(output + 1).collect::<Vec<_>>().join("\n") + "\n",
    )
    .unwrap();
    let workspace = dir.0.join("worktrees").join(&id);
    git(&workspace, &["reset", "--hard", "HEAD^"]);
    let turn = dir.0.join("worktrees").join(format!(
        ".turn-{id}-{}-1",
        hex::encode(Sha256::digest(b"fmn_work"))
    ));
    git(
        &workspace,
        &[
            "worktree",
            "add",
            "--detach",
            turn.to_str().unwrap(),
            "HEAD",
        ],
    );
    std::fs::write(turn.join("turn-file"), "accepted turn").unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let c = loop {
        match Coordinator::open(&dir.0, settings.clone(), Box::new(Writing)) {
            Ok(c) => break c,
            Err(_) => {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    };
    assert!(resumed_after_restart(&dir.0, &id));
    wait_final(&c, &id);
    let p = c.run(&id).unwrap();
    assert_eq!(p.status, "succeeded");
    assert_eq!(
        std::fs::read_to_string(workspace.join("turn-file")).unwrap(),
        "accepted turn"
    );
    assert_eq!(
        p.events
            .iter()
            .filter(|e| e.kind == "card_output" && e.card_id == "fmn_work")
            .count(),
        1
    );
    assert!(
        p.events
            .iter()
            .any(|e| e.kind == "workspace_commit" && e.card_id == "fmn_work")
    );
}

#[test]
fn a_start_repeated_with_its_request_id_answers_the_run_it_made() {
    // A client that lost the answer to a start sends it again with the
    // same key: it gets the run already made, never a second run; a new
    // key starts a new run.
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let keyed = |key: &str| RunStart {
        request_id: key.into(),
        ..request()
    };
    let first = c.start_relay(keyed("req-1")).unwrap();
    wait_final(&c, &first);
    assert_eq!(c.start_relay(keyed("req-1")).unwrap(), first);
    assert_eq!(c.list(None, false).unwrap().len(), 1);
    assert_eq!(c.run(&first).unwrap().request_id, "req-1");
    let second = c.start_relay(keyed("req-2")).unwrap();
    assert_ne!(second, first);
    wait_final(&c, &second);
    assert_eq!(c.list(None, false).unwrap().len(), 2);
}

/// The run it made may not be readable by then (ahjo-vdko): its first event
/// still tells whose it is, and without that nothing is started.
#[test]
fn a_start_repeated_beside_an_unread_run_starts_no_second_one() {
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let keyed = |key: &str| RunStart {
        request_id: key.into(),
        ..request()
    };
    let first = c.start_relay(keyed("req-1")).unwrap();
    wait_final(&c, &first);
    let ledger = dir.0.join("runs").join(format!("{first}.ndjson"));
    let whole = std::fs::read_to_string(&ledger).unwrap();
    std::fs::write(&ledger, &whole[..whole.len() - 5]).unwrap();
    assert!(c.run(&first).is_err());
    assert_eq!(c.start_relay(keyed("req-1")).unwrap(), first);
    // It is known not to be this one's.
    let second = c.start_relay(keyed("req-2")).unwrap();
    assert_ne!(second, first);
    wait_final(&c, &second);

    let (_, rest) = whole.split_at(20);
    std::fs::write(&ledger, format!("sk-secret{rest}")).unwrap();
    let ahjo_relay_engine::AdmissionFailure::Refused(error) =
        c.start_relay(keyed("req-1")).unwrap_err()
    else {
        panic!("the start is refused");
    };
    assert_eq!(error.code, "run_unread");
    let file = format!("nothing was started: {first}.ndjson, line 1, column 1: not valid JSON");
    assert!(error.message.starts_with(&file), "{}", error.message);
    // Moved away first, a run that did the work would have it done again.
    let todo = format!(
        "Repair it and restart the node. Only if that run did not do this work, move its files \
         ({first}.*) out of the relays' runs folder instead"
    );
    assert!(error.message.contains(&todo), "{}", error.message);
    assert!(!error.message.contains("sk-secret"), "{}", error.message);
    // Another run is surely the one, or no key was given.
    assert_eq!(c.start_relay(keyed("req-2")).unwrap(), second);
    let third = c.start_relay(request()).unwrap();
    wait_final(&c, &third);

    // A node that died as it wrote the first event had sent out no work.
    for (key, left) in [("req-3", &whole[..20]), ("req-4", "")] {
        std::fs::write(&ledger, left).unwrap();
        let started = c.start_relay(keyed(key)).unwrap();
        wait_final(&c, &started);
    }
    // Its worker may still write in the folder that goes now.
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
}

/// `run show` tells a chat why the relay a run froze cannot be read.
#[test]
fn a_broken_frozen_relay_is_named_and_not_quoted() {
    let dir = Scratch::new();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = c.start_relay(request()).unwrap();
    wait_final(&c, &id);
    let file = dir.0.join("runs").join(format!("{id}.snapshot.toml"));
    std::fs::write(file, "schema = 9\nkey sk-secret here\n").unwrap();
    let error = c.frozen_relay(&id).unwrap_err();
    let told = format!("{id}.snapshot.toml, line 2, column 5: not valid TOML. Repair it");
    assert!(error.message.starts_with(&told), "{}", error.message);
    assert!(!error.message.contains("sk-secret"), "{}", error.message);
    // Its worker may still write in the folder that goes now.
    c.shutdown(Instant::now() + Duration::from_secs(10))
        .unwrap();
}

/// The reopened coordinator resumed the run itself, as #123 decided.
fn resumed_after_restart(root: &std::path::Path, id: &str) -> bool {
    ahjo_relay_engine::Ledger::new(root.join("runs").join(format!("{id}.ndjson")), id)
        .read()
        .unwrap()
        .iter()
        .any(|e| e.kind == "run_resumed" && e.actor == "ahjo:restart")
}

/// The stopped worker's own block landed before the next coordinator took
/// the run up again: the lock kept the two apart.
fn shutdown_block_taken_up_by_restart(root: &std::path::Path, id: &str) -> bool {
    let events = ahjo_relay_engine::Ledger::new(root.join("runs").join(format!("{id}.ndjson")), id)
        .read()
        .unwrap();
    let block = events
        .iter()
        .position(|e| e.kind == "run_blocked" && e.data["code"] == "coordinator_shutdown");
    let resume = events
        .iter()
        .position(|e| e.kind == "run_resumed" && e.actor == "ahjo:restart");
    matches!((block, resume), (Some(block), Some(resume)) if block < resume)
}

#[tokio::test(flavor = "multi_thread")]
async fn wait_reports_a_user_gate_once_and_wakes_concurrent_drivers() {
    use ahjo_relay_engine::WaitUntil;
    use std::sync::Condvar;
    struct HeldLab(Arc<(std::sync::Mutex<bool>, Condvar)>);
    impl Executor for HeldLab {
        fn execute_step(
            &self,
            execution: StepExecution,
            sink: ExecutionSink,
        ) -> Result<StepResult, ahjo_relay_engine::Error> {
            let (lock, signal) = &*self.0;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = signal.wait(released).unwrap();
            }
            LabExecutor.execute_step(execution, sink)
        }
    }
    let dir = Scratch::new();
    let path = dir.0.join("relays/hello.relay.toml");
    let relay = std::fs::read_to_string(&path).unwrap()
        .replace("[[end]]", "[[gate]]\nid = \"gate_review\"\ntitle = \"Review\"\nkinds = [\"user\"]\n\n[[end]]")
        .replace("to = \"end_done:in\"", "to = \"gate_review:in\"\n\n[[wire]]\nid = \"edge_pass\"\nfrom = \"gate_review:pass\"\nto = \"end_done:in\"");
    let relay = format!(
        "{relay}\n[[end]]\nid = \"end_rejected\"\ntitle = \"Rejected\"\noutcome = \"rejected\"\n\n[[wire]]\nid = \"edge_fail\"\nfrom = \"gate_review:fail\"\nto = \"end_rejected:in\"\n"
    );
    std::fs::write(path, relay).unwrap();
    let held = Arc::new((std::sync::Mutex::new(false), Condvar::new()));
    let c = Coordinator::open(
        &dir.0,
        RunSettings::default(),
        Box::new(HeldLab(held.clone())),
    )
    .unwrap();
    let id = c.start_relay_as_old_node(request()).unwrap();
    let mut waiters = Vec::new();
    for _ in 0..20 {
        let c = c.clone();
        let id = id.clone();
        waiters.push(tokio::spawn(async move {
            c.wait_run(&id, WaitUntil::NeedsYou, None, Duration::from_secs(10))
                .await
                .unwrap()
        }));
    }
    tokio::task::yield_now().await;
    *held.0.lock().unwrap() = true;
    held.1.notify_all();
    let mut cursor = 0;
    for waiter in waiters {
        // A driver the gate did not wake answers "timeout" when its own
        // ten seconds are up, so no clock is held against the step here:
        // how long the step takes to reach the gate is the machine's.
        let answer = waiter.await.unwrap();
        assert_eq!(answer.outcome, "needs-you");
        assert_eq!(answer.run.waiting_gates[0].gate_id, "gate_review");
        cursor = answer.cursor;
    }
    let timeout = c
        .wait_run(
            &id,
            WaitUntil::NeedsYou,
            Some(cursor),
            Duration::from_millis(30),
        )
        .await
        .unwrap();
    assert_eq!(timeout.outcome, "timeout");
    assert_eq!(timeout.run.status, "waiting_user");
    let seq = timeout.run.waiting_gates[0].requested_seq;
    let c2 = c.clone();
    let id2 = id.clone();
    let changed = tokio::spawn(async move {
        c2.wait_run(
            &id2,
            WaitUntil::AnyChange,
            Some(cursor),
            Duration::from_secs(10),
        )
        .await
        .unwrap()
    });
    c.record_verdict(
        &id,
        "gate_review",
        ahjo_relay_model::UserVerdict {
            requested_seq: seq,
            verdict: "pass".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let answer = changed.await.unwrap();
    assert!(answer.cursor > cursor);
    let final_answer = c
        .wait_run(&id, WaitUntil::Final, None, Duration::from_secs(10))
        .await
        .unwrap();
    assert_eq!(final_answer.outcome, "final");
    assert_eq!(final_answer.run.status, "succeeded");
    assert_eq!(
        c.wait_run(
            &id,
            WaitUntil::Final,
            Some(final_answer.cursor),
            Duration::ZERO
        )
        .await
        .unwrap()
        .outcome,
        "final"
    );
}

#[test]
fn an_implicit_output_can_name_the_input_card() {
    let dir = Scratch::new();
    std::fs::write(
        dir.0.join("relays/hello.relay.toml"),
        r#"schema = 7
id = "msn_hello"
slug = "hello"
title = "Hello"
rev = 1

[[input_card]]
id = "inp_hello"
title = "Hello"

[[end]]
id = "end_done"
title = "Done"
outcome = "done"

[[wire]]
id = "edge_direct"
from = "inp_hello:out"
to = "end_done:in"
"#,
    )
    .unwrap();
    let coordinator =
        Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let id = coordinator.start_relay(request()).unwrap();
    wait_final(&coordinator, &id);
    let run = coordinator.run(&id).unwrap();
    assert_eq!(run.status, "succeeded");
    assert_eq!(run.outputs.len(), 1);
    assert_eq!(run.outputs[0].card_id, "inp_hello");
}

/// The block is in the ledger, and its worker is still at work on its end.
#[test]
fn a_run_resumes_as_soon_as_it_is_seen_to_have_blocked() {
    let dir = Scratch::new();
    let settings = RunSettings {
        on_block: Some(ahjo_relay_engine::OnBlock(Arc::new(|_, _| {
            std::thread::sleep(Duration::from_millis(300));
        }))),
        ..Default::default()
    };
    let c = Coordinator::open(&dir.0, settings, Box::new(MissingOutput)).unwrap();
    let id = c.start_relay(request()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    for _ in 0..3 {
        while c.run(&id).unwrap().status != "blocked" {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(2));
        }
        c.resume(&id, Default::default()).unwrap();
    }
    // The last resume's worker still writes in the scratch folder: wait for
    // it to block again and stop the coordinator, which waits for its
    // workers, before the folder is removed (it was not empty, ahjo-ppgp).
    while c.run(&id).unwrap().status != "blocked" {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    c.shutdown(Instant::now() + Duration::from_secs(60))
        .unwrap();
}
