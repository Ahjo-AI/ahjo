//! The meter on a cgroup tree of its own: folders and files shaped as
//! cgroupfs makes them, heavy's reservation file, a journal that is a
//! script, and a child process of the test as the job. Nothing of the
//! machine's own is measured or touched.
#![cfg(target_os = "linux")]

use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::Duration;

use ahjo_admission::{CardNeed, Class, Needs};
use ahjo_host::admission::{
    Admission, Ages, Ask, Asker, Card, Ledger, Outcome, Pool, Readings, Taken, Windows, clock_ms,
};
use ahjo_host::heavy::Heavy;
use ahjo_host::history;
use ahjo_host::meter::{Meter, Settings, Sources};
use ahjo_host_contract::Reading;
use ahjo_host_contract::claims::{self, AskedOf, ClaimEvent, ClaimLine};
use ahjo_host_contract::history::JobOutcome;
use ahjo_host_contract::record::{
    FoundBy, GroupAttribution, GroupEvent, GroupSample, HourLoad, MachineSample, Measured,
    SampleCadence, UserRef,
};
use ahjo_node_kit::events::Log;

const MANAGER: &str = "user.slice/user-1000.slice/user@1000.service";
const GIB: u64 = 1 << 30;

struct Machine {
    dir: PathBuf,
    settings: Settings,
    /// The node's events, which say why a meter stopped.
    events: Arc<Log>,
}

impl Machine {
    fn new(label: &str) -> Machine {
        let dir = ahjo_testkit::fresh_dir(label);
        let root = dir.join("cgroup");
        std::fs::create_dir_all(root.join(MANAGER).join("app.slice")).unwrap();
        let state = dir.join("heavy-state");
        std::fs::create_dir_all(&state).unwrap();
        // The journal: every unit asked about was killed at its ceiling.
        let journalctl = dir.join("journalctl");
        std::fs::write(
            &journalctl,
            r#"#!/bin/sh
for arg in "$@"; do
  case "$arg" in
    USER_UNIT=*) unit=${arg#USER_UNIT=} ;;
    _TRANSPORT=kernel) exit 0 ;;
  esac
done
now=$(date +%s%6N)
echo "{\"MESSAGE_ID\":\"fe6faa94e7774663a0da52717891d8ef\",\"USER_UNIT\":\"$unit\",\"__REALTIME_TIMESTAMP\":\"$now\"}"
echo "{\"MESSAGE_ID\":\"d9b373ed55a64feb8242e02dbe79a49c\",\"USER_UNIT\":\"$unit\",\"UNIT_RESULT\":\"oom-kill\",\"__REALTIME_TIMESTAMP\":\"$now\"}"
echo "{\"MESSAGE_ID\":\"ae8f7b866b0347b9af31fe1c80b127c0\",\"USER_UNIT\":\"$unit\",\"CPU_USAGE_NSEC\":\"2600406000\",\"__REALTIME_TIMESTAMP\":\"$now\"}"
"#,
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&journalctl, std::fs::Permissions::from_mode(0o755)).unwrap();
        let settings = Settings {
            records: dir.join("records"),
            node: "test-node".into(),
            build: "test".into(),
            root,
            tops: vec!["user.slice".into()],
            other_slices: vec!["system.slice".into()],
            proc: "/proc".into(),
            uid: 1000,
            journalctl: Some(journalctl),
            private: ahjo_host::meter::hours::PrivateList::default(),
            powershell: None,
            sources: Sources {
                heavy_state: Some(state),
                gpu_claims: Some(dir.join("no-claims.json")),
                proc: "/proc".into(),
                passwd: "/etc/passwd".into(),
            },
            job_every: Duration::from_millis(200),
            held_every: Duration::from_millis(50),
            minute: Duration::ZERO,
            attribute_after: Duration::from_millis(500),
            ending_after: Duration::from_millis(200),
        };
        Machine {
            dir,
            settings,
            events: Arc::new(Log::default()),
        }
    }

    fn root(&self) -> &Path {
        &self.settings.root
    }

    fn start(&self) -> Meter {
        Meter::start(self.settings.clone(), self.events.clone())
    }

    /// A group as cgroupfs shows it, holding `pid`. The kernel shows a new
    /// group whole; here its files come one by one, so its first samples
    /// may be partial. Its process comes first, for the attribution.
    fn group(&self, rel: &str, pid: u32) {
        let dir = self.root().join(rel);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("cgroup.procs"), format!("{pid}\n")).unwrap();
        for (file, text) in [
            (
                "memory.stat",
                "anon 1000\nfile 2000\nkernel 30\nshmem 0\nfile_mapped 500\nworkingset_refault_file 0\npgmajfault 1\n",
            ),
            ("memory.events", "low 0\nhigh 0\nmax 3\noom 1\noom_kill 1\n"),
            ("memory.current", "3030\n"),
            ("memory.swap.current", "0\n"),
            ("memory.peak", "8192\n"),
            ("memory.swap.peak", "0\n"),
            ("memory.max", "4096\n"),
            (
                "memory.pressure",
                "some avg10=0.00 avg60=0.00 avg300=0.00 total=10\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=5\n",
            ),
            (
                "io.pressure",
                "some avg10=0.00 avg60=0.00 avg300=0.00 total=7\nfull avg10=0.00 avg60=0.00 avg300=0.00 total=2\n",
            ),
            ("cpu.stat", "usage_usec 4200\n"),
            ("pids.current", "1\n"),
        ] {
            std::fs::write(dir.join(file), text).unwrap();
        }
    }

    fn lines<T: serde::de::DeserializeOwned>(&self, file: &str) -> Vec<T> {
        let path = self.settings.records.join(file);
        let mut text = std::fs::read_to_string(&path).unwrap_or_default();
        if path.is_dir() {
            for entry in std::fs::read_dir(&path).unwrap() {
                text += &std::fs::read_to_string(entry.unwrap().path()).unwrap();
            }
        }
        text.lines()
            .map(|line| serde_json::from_str(line).unwrap_or_else(|e| panic!("{line}: {e}")))
            .collect()
    }

    async fn until<T: serde::de::DeserializeOwned>(
        &self,
        file: &str,
        what: &str,
        found: impl Fn(&[T]) -> bool,
    ) -> Vec<T> {
        let deadline = tokio::time::Instant::now() + ahjo_testkit::timeout(Duration::from_secs(10));
        loop {
            let lines = self.lines::<T>(file);
            if found(&lines) {
                return lines;
            }
            if tokio::time::Instant::now() >= deadline {
                let said: Vec<String> =
                    self.events.listen().0.into_iter().map(|e| e.text).collect();
                let text =
                    std::fs::read_to_string(self.settings.records.join(file)).unwrap_or_default();
                panic!("no {what} in {file}\nevents: {said:#?}\n{file}:\n{text}");
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
}

/// A process to stand for the job, with an environment of its own.
fn job_process(cwd: &Path) -> Child {
    Command::new("sleep")
        .arg("60")
        .env_clear()
        .env("SECRET_TOKEN", "sk-do-not-record")
        .current_dir(cwd)
        .stdin(Stdio::null())
        .spawn()
        .unwrap()
}

fn appeared(lines: &[GroupEvent], unit: &str) -> Option<(String, FoundBy, SampleCadence)> {
    lines.iter().find_map(|line| match line {
        GroupEvent::Appeared(a) if a.unit == unit => Some((a.group.clone(), a.found, a.cadence)),
        _ => None,
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_jobs_life_is_measured_from_outside_and_its_end_read_from_the_journal() {
    let machine = Machine::new("meter-job");
    let meter = machine.start();
    machine
        .until::<GroupEvent>("groups.jsonl", "start", |lines| {
            matches!(lines.first(), Some(GroupEvent::Started(_)))
        })
        .await;

    let mut job = job_process(&machine.dir);
    let token = "64b5d561b0e54382970768f1f5c59485";
    std::fs::write(
        machine
            .settings
            .sources
            .heavy_state
            .as_ref()
            .unwrap()
            .join(format!("reservation-{token}")),
        format!(
            r#"{{"pid": {}, "note": "secret-tool --password hunter2", "memory_mb": 2048,
                "windows_mb": 0, "since_epoch": 1797018136.9, "user": "perttu"}}"#,
            job.id()
        ),
    )
    .unwrap();
    let unit = format!("heavy-{token}.scope");
    let rel = format!("{MANAGER}/heavyjobs.slice/{unit}");
    machine.group(&rel, job.id());

    let groups = machine
        .until::<GroupEvent>("groups.jsonl", "the job", |lines| {
            appeared(lines, &unit).is_some()
        })
        .await;
    let (group, found, cadence) = appeared(&groups, &unit).unwrap();
    assert_eq!((found, cadence), (FoundBy::Event, SampleCadence::Job));

    let attribution = machine
        .until::<GroupAttribution>("attribution.jsonl", "its attribution", |lines| {
            lines.iter().any(|a| a.group == group)
        })
        .await;
    let attribution = attribution.iter().find(|a| a.group == group).unwrap();
    assert_eq!(attribution.pid, Measured::Value(job.id()));
    assert_eq!(attribution.program, Measured::Value("sleep".into()));
    assert_eq!(attribution.heavy.as_ref().map(|h| h.memory), Some(2 << 30));
    assert_eq!(attribution.session, Measured::not("it runs outside tmux"));

    // Sampled every 200 ms while it runs, each figure as its file says.
    machine
        .until::<GroupSample>("series", "three whole samples", |lines| {
            lines
                .iter()
                .filter(|s| {
                    s.group == group
                        && s.anon == Measured::Value(1000)
                        && s.oom_kills == Measured::Value(1)
                        && s.memory_peak == Measured::Value(8192)
                })
                .count()
                >= 3
        })
        .await;

    // The kernel removes the cgroup at its end; the journal says why.
    std::fs::remove_dir_all(machine.root().join(&rel)).unwrap();
    job.kill().unwrap();
    job.wait().unwrap();
    let groups = machine
        .until::<GroupEvent>("groups.jsonl", "its end", |lines| {
            lines
                .iter()
                .any(|l| matches!(l, GroupEvent::Ended(e) if e.group == group))
        })
        .await;
    let ended = groups
        .iter()
        .find_map(|l| match l {
            GroupEvent::Ended(e) if e.group == group => Some(e.clone()),
            _ => None,
        })
        .unwrap();
    assert!(ended.at.is_some());
    assert!(ended.last_sample_at.is_some_and(|t| t <= ended.at.unwrap()));
    let ending = ended.ending.value().expect("the journal answered");
    assert_eq!(ending.result.as_deref(), Some("oom-kill"));
    assert_eq!(ending.kernel_oom_kills, 1);
    assert_eq!(ending.oomd_killed, None);
    assert_eq!(ending.cpu_usec, Some(2_600_406));

    // Nothing more is read once no job runs.
    let count = machine.lines::<GroupSample>("series").len();
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(machine.lines::<GroupSample>("series").len(), count);

    // A minute of the node: the machine's line, with the slices. The
    // slice's count of kills still holds the ended job's.
    let slice = machine.root().join(MANAGER).join("heavyjobs.slice");
    std::fs::write(slice.join("memory.events"), "max 3\noom 1\noom_kill 1\n").unwrap();
    meter.readings().send(Reading::default()).await.unwrap();
    let machine_lines = machine
        .until::<MachineSample>("machine", "a machine line", |lines| !lines.is_empty())
        .await;
    let line = &machine_lines[0];
    let slice = &line.slices[&format!("{MANAGER}/heavyjobs.slice")];
    assert_eq!(
        slice.value().map(|s| &s.oom_kills),
        Some(&Measured::Value(1))
    );
    assert_eq!(
        line.windows,
        Measured::not("Windows is not reachable from this node")
    );

    for file in ["groups.jsonl", "attribution.jsonl", "series", "machine"] {
        let path = machine.settings.records.join(file);
        let text = if path.is_dir() {
            std::fs::read_dir(&path)
                .unwrap()
                .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
                .collect()
        } else {
            std::fs::read_to_string(&path).unwrap()
        };
        for private in ["hunter2", "secret-tool", "sk-do-not-record"] {
            assert!(!text.contains(private), "{file} holds {private}");
        }
    }
    drop(meter);
    std::fs::remove_dir_all(&machine.dir).unwrap();
}

/// Host's admission as `ahjo host run` sets it up: its ledger beside the
/// meter's records, its jobs in a slice of their own.
fn admission(machine: &Machine) -> Admission {
    Admission {
        folder: machine.settings.records.clone(),
        record: machine.settings.records.join("claims.jsonl"),
        cgroups: machine.root().to_owned(),
        job_slice: Path::new(MANAGER).join("hostjobs.slice"),
        proc: "/proc".into(),
        limits: ahjo_admission::Settings {
            pool: 16 * GIB,
            wsl_total: 32 * GIB,
            wsl_floor: 8 * GIB,
            windows_floor: 4 * GIB,
            windows_ramp_ms: 1,
            all_core_jobs: 2,
            card_headroom: 0,
            front_after_ms: 600_000,
            repeated_within_ms: 600_000,
        },
        // Old readings are another test's.
        ages: Ages {
            windows: 600_000,
            card: 600_000,
            pool: 600_000,
            wsl: 600_000,
        },
        meter_tells_within: Duration::ZERO,
        look_every: Duration::from_secs(1),
        repeat_every: Duration::from_secs(1),
        tell: |why| eprintln!("{why}"),
    }
}

/// Asks for `hold` bytes in this process's name, on a machine with room for
/// all its pool lets in, until there is an answer or `stop` is closed.
fn ask(
    host: &Admission,
    claim: &str,
    hold: u64,
    card: Option<CardNeed>,
    stop: std::os::unix::net::UnixStream,
) -> Outcome {
    let read = |ledger: &Ledger| {
        let with_group = ledger.granted.iter().filter(|g| g.group.is_some());
        Readings {
            windows: Some(Taken {
                at: clock_ms(),
                value: Windows::Absent,
            }),
            card: Some(Taken {
                at: clock_ms(),
                value: Card {
                    total: 16 * GIB,
                    free: 16 * GIB,
                },
            }),
            windows_asked: ahjo_host::admission::AskWindows::Anew,
            card_fails: None,
            pool: Some(Taken {
                at: clock_ms(),
                value: Pool {
                    held: with_group.map(|g| (g.claim.clone(), Some(0))).collect(),
                    other: 0,
                },
            }),
            wsl_available: Some(Taken {
                at: clock_ms(),
                value: 30 * GIB,
            }),
        }
    };
    let ask = Ask {
        claim: claim.into(),
        class: Class::Agent,
        needs: Needs {
            hold,
            ceiling: hold,
            windows: 0,
            card,
            all_cores: false,
        },
        from: None,
        unit: Some(format!("host-{claim}.scope")),
        asker: Asker {
            program: Measured::Value("sleep".into()),
            user: UserRef {
                uid: 1000,
                name: None,
            },
            project_folder: Measured::Value("/w/project".into()),
            session: Measured::not("a test"),
            within: None,
            kind: None,
            declared: claims::Needs {
                wsl_memory: Some(hold),
                wsl_ceiling: None,
                windows_memory: None,
                gpu: None,
                all_cores: false,
            },
        },
    };
    host.wait(ask, read, Some(stop.as_fd())).unwrap()
}

/// A job Host admitted, from its asking to its end, beside a job of
/// heavy's: Host's ledger and claims, the meter, and what `ahjo heavy`
/// answers from the one record.
#[tokio::test(flavor = "multi_thread")]
async fn a_job_of_hosts_is_told_with_its_claim_and_card_as_one_of_heavys_is() {
    let machine = Machine::new("meter-host-job");
    let host = admission(&machine);
    std::fs::create_dir_all(machine.root().join(&host.job_slice)).unwrap();
    std::fs::write(
        machine.root().join(&host.job_slice).join("cgroup.events"),
        "populated 0\n",
    )
    .unwrap();
    // The root's own file, by which a folder gone below it is a job's end.
    std::fs::write(machine.root().join("cgroup.procs"), "").unwrap();
    host.create().unwrap();
    let meter = machine.start();

    let (_open, stop) = std::os::unix::net::UnixStream::pair().unwrap();
    let card = Some(CardNeed::Memory(2 * GIB));
    assert_eq!(ask(&host, "runs", 3 * GIB, card, stop), Outcome::Granted);
    let (mut job, mut other) = (job_process(&machine.dir), job_process(&machine.dir));
    let unit = "host-runs.scope";
    let rel = host.job_slice.join(unit);
    machine.group(rel.to_str().unwrap(), job.id());
    std::fs::write(
        machine.root().join(&rel).join("cgroup.events"),
        "populated 1\n",
    )
    .unwrap();
    host.confirm("runs", &rel).unwrap();
    let heavys = format!("{MANAGER}/heavyjobs.slice/heavy-other.scope");
    machine.group(&heavys, other.id());

    let groups = machine
        .until::<GroupEvent>("groups.jsonl", "both jobs", |lines| {
            appeared(lines, unit).is_some() && appeared(lines, "heavy-other.scope").is_some()
        })
        .await;
    let (group, _, cadence) = appeared(&groups, unit).unwrap();
    assert_eq!(cadence, SampleCadence::Job);
    let lines = machine
        .until::<GroupAttribution>("attribution.jsonl", "its attribution", |lines| {
            lines.iter().any(|a| a.group == group)
        })
        .await;
    let told = lines.iter().find(|a| a.group == group).unwrap();
    assert_eq!(told.pid, Measured::Value(job.id()));
    let reserved = told.heavy.as_ref().expect("Host's reservation");
    assert_eq!((reserved.memory, reserved.windows_memory), (3 * GIB, 0));
    let granted = std::fs::read_to_string(machine.settings.records.join("claims.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<ClaimLine>(line).unwrap())
        .find(|line| matches!(line.event, ClaimEvent::Granted { .. }))
        .unwrap()
        .at;
    assert!(
        granted.abs_diff(reserved.since) < told.at.abs_diff(reserved.since),
        "{granted} {told:?}"
    );
    let on_card = told.gpu.value().cloned().flatten().expect("its card use");
    assert_eq!(on_card.budget, 2 * GIB);

    // Another request, for more than the pool has left.
    let (open, stop) = std::os::unix::net::UnixStream::pair().unwrap();
    let waiting = {
        let host = host.clone();
        std::thread::spawn(move || ask(&host, "waits", 14 * GIB, None, stop))
    };
    machine
        .until::<ClaimLine>("claims.jsonl", "the wait", |lines| {
            lines.iter().any(|line| {
                line.claim == "waits" && matches!(line.event, ClaimEvent::Waited { .. })
            })
        })
        .await;
    let heavy = Heavy::new(Some(machine.settings.records.clone()), "/proc".into());
    let now = || std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as u64;
    let shown = heavy.show("n".into(), now()).unwrap();
    assert_eq!((shown.running, shown.waiting), (2, 1), "{shown:?}");
    drop(open);
    assert_eq!(waiting.join().unwrap(), Outcome::Stopped);

    // A sample first, so its memory is measured.
    machine
        .until::<GroupSample>("series", "a sample", |lines| {
            lines.iter().any(|s| s.group == group && s.held().is_some())
        })
        .await;
    std::fs::remove_dir_all(machine.root().join(&rel)).unwrap();
    job.kill().unwrap();
    job.wait().unwrap();
    host.release("runs", Some(0), None).unwrap();
    machine
        .until::<GroupEvent>("groups.jsonl", "its end", |lines| {
            lines
                .iter()
                .any(|l| matches!(l, GroupEvent::Ended(e) if e.group == group))
        })
        .await;
    let shown = heavy.show("n".into(), now()).unwrap();
    assert_eq!((shown.running, shown.waiting), (1, 0), "{shown:?}");
    let records = Some(machine.settings.records.as_path());
    let private = &machine.settings.private;
    let listed = history::show(records, private, Default::default(), "n".into(), now()).unwrap();
    let job = listed.jobs.iter().find(|job| job.claim == "runs").unwrap();
    assert_eq!(job.asked_of, AskedOf::Host);
    assert_eq!(job.project.as_deref(), Some("project"));
    assert_eq!(job.outcome, JobOutcome::Done);
    assert_eq!(job.held_at_least, Measured::Value(1030));
    drop(meter);
    other.kill().unwrap();
    other.wait().unwrap();
    std::fs::remove_dir_all(&machine.dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_names_its_gap_keeps_the_groups_that_lived_through_it_and_ends_the_rest() {
    let machine = Machine::new("meter-restart");
    let kept = job_process(&machine.dir);
    let mut lost = job_process(&machine.dir);
    let kept_rel = format!("{MANAGER}/app.slice/kept.service");
    let lost_rel = format!("{MANAGER}/app.slice/lost.service");
    machine.group(&kept_rel, kept.id());
    machine.group(&lost_rel, lost.id());

    let meter = machine.start();
    let groups = machine
        .until::<GroupEvent>("groups.jsonl", "both services", |lines| {
            appeared(lines, "kept.service").is_some() && appeared(lines, "lost.service").is_some()
        })
        .await;
    let (kept_id, found, cadence) = appeared(&groups, "kept.service").unwrap();
    assert_eq!((found, cadence), (FoundBy::Start, SampleCadence::Minute));
    let (lost_id, _, _) = appeared(&groups, "lost.service").unwrap();
    drop(meter);
    tokio::time::sleep(Duration::from_millis(300)).await;

    // While the node is down, one service stops and another starts.
    std::fs::remove_dir_all(machine.root().join(&lost_rel)).unwrap();
    lost.kill().unwrap();
    lost.wait().unwrap();
    let new = job_process(&machine.dir);
    machine.group(&format!("{MANAGER}/app.slice/new.service"), new.id());

    let meter = machine.start();
    let groups = machine
        .until::<GroupEvent>("groups.jsonl", "the second start's lines", |lines| {
            lines
                .iter()
                .any(|l| matches!(l, GroupEvent::Ended(e) if e.group == lost_id))
                && appeared(lines, "new.service").is_some()
        })
        .await;
    let starts: Vec<_> = groups
        .iter()
        .filter_map(|l| match l {
            GroupEvent::Started(s) => Some(s.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(starts.len(), 2);
    let second = &starts[1];
    assert!(second.gap_from.is_some_and(|from| from < second.at));
    let continuing: Vec<&str> = second.continuing.iter().map(|o| o.group.as_str()).collect();
    assert_eq!(continuing, [kept_id.as_str()], "kept goes on under its id");
    let kept_appearances = groups
        .iter()
        .filter(|l| matches!(l, GroupEvent::Appeared(a) if a.group == kept_id))
        .count();
    assert_eq!(kept_appearances, 1, "no second appeared line");
    let ended = groups
        .iter()
        .find_map(|l| match l {
            GroupEvent::Ended(e) if e.group == lost_id => Some(e.clone()),
            _ => None,
        })
        .unwrap();
    assert_eq!(ended.at, None, "it went in the gap");
    assert_eq!(ended.last_sample_at, None);
    assert_eq!(appeared(&groups, "new.service").unwrap().1, FoundBy::Start);

    drop(meter);
    for mut child in [kept, new] {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    std::fs::remove_dir_all(&machine.dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_used_again_quickly_is_a_new_group_and_the_old_ones_end_once() {
    let machine = Machine::new("meter-reuse");
    let process = job_process(&machine.dir);
    let meter = machine.start();
    machine
        .until::<GroupEvent>("groups.jsonl", "start", |lines| !lines.is_empty())
        .await;
    let rel = format!("{MANAGER}/app.slice/again.service");
    // Faster than the meter takes its events: several groups at one path.
    // Each removed folder is held open so its inode is not given to the
    // next, as cgroupfs never does at once (it counts inodes up).
    let mut held = Vec::new();
    for _ in 0..5 {
        machine.group(&rel, process.id());
        held.push(std::fs::File::open(machine.root().join(&rel)).unwrap());
        std::fs::remove_dir_all(machine.root().join(&rel)).unwrap();
    }
    machine.group(&rel, process.id());
    let inode =
        std::os::unix::fs::MetadataExt::ino(&std::fs::metadata(machine.root().join(&rel)).unwrap());
    let last = format!("test-node:{}:{inode}", boot_id());
    machine
        .until::<GroupEvent>("groups.jsonl", "the last group", |lines| {
            lines
                .iter()
                .any(|l| matches!(l, GroupEvent::Appeared(a) if a.group == last))
        })
        .await;
    // The journal is asked before an end is written, which takes as long as
    // it takes: every group but the last ends.
    machine
        .until::<GroupEvent>("groups.jsonl", "the end of each group before", |lines| {
            let ended = |group: &String| {
                (lines.iter()).any(|l| matches!(l, GroupEvent::Ended(e) if e.group == *group))
            };
            lines.iter().all(|line| match line {
                GroupEvent::Appeared(a) if a.unit == "again.service" => {
                    a.group == last || ended(&a.group)
                }
                _ => true,
            })
        })
        .await;
    // Let any late event in: one more line for a group is a fault.
    tokio::time::sleep(Duration::from_millis(800)).await;
    let groups: Vec<GroupEvent> = machine.lines("groups.jsonl");
    let mut open = std::collections::BTreeSet::new();
    for line in &groups {
        match line {
            GroupEvent::Appeared(a) if a.unit == "again.service" => {
                assert!(open.insert(a.group.clone()), "{} appeared twice", a.group);
            }
            GroupEvent::Ended(e) => {
                assert!(open.remove(&e.group), "{} ended unopened", e.group);
            }
            _ => {}
        }
    }
    let open: Vec<_> = open.into_iter().collect();
    assert_eq!(open, [last], "only the group there now is open");
    drop((meter, held));
    let mut process = process;
    process.kill().unwrap();
    process.wait().unwrap();
    std::fs::remove_dir_all(&machine.dir).unwrap();
}

fn boot_id() -> String {
    std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
        .unwrap()
        .trim()
        .to_owned()
}

/// A start works out the hours its records hold and `hours.jsonl` lacks,
/// once; the hour so far is kept as each machine line is written.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_sums_up_the_hours_before_it_and_keeps_the_hour_so_far() {
    let machine = Machine::new("meter-hours");
    let records = &machine.settings.records;
    std::fs::create_dir_all(records.join("machine")).unwrap();
    // Two days ago, two minutes of one hour, the machine a quarter busy.
    let day_ms = 86_400_000;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let hour = (now - 2 * day_ms) / 3_600_000 * 3_600_000;
    let day = ahjo_host::meter::hours::day(hour);
    let line = |t: u64, busy: u64| {
        serde_json::json!({"v": 1, "t": t,
            "wsl": {"total": 100, "available": 60, "swap_total": 0, "swap_free": 0},
            "cpu": {"busy_usec": busy, "total_usec": busy * 4},
            "pressure": {"not_measured": "x"}, "windows": {"not_measured": "x"},
            "gpu": {"not_measured": "x"}, "slices": {}, "disks": []})
        .to_string()
    };
    std::fs::write(
        records.join("machine").join(format!("{day}.jsonl")),
        format!(
            "{}\n{}\n",
            line(hour + 60_000, 1000),
            line(hour + 120_000, 2000)
        ),
    )
    .unwrap();

    let meter = machine.start();
    let hours = machine
        .until::<HourLoad>("hours.jsonl", "the hours before the start", |lines| {
            lines.iter().any(|h| h.hour == hour)
        })
        .await;
    let summed = hours.iter().find(|h| h.hour == hour).unwrap();
    assert_eq!(summed.minutes, 2);
    assert_eq!(summed.processor, Some(25.));
    assert_eq!(summed.linux_peak, Some(40));
    assert!(
        hours.iter().all(|h| h.hour < now / 3_600_000 * 3_600_000),
        "the hour the meter started in is summed when it ends"
    );
    let mut starts: Vec<u64> = hours.iter().map(|h| h.hour).collect();
    starts.dedup();
    assert_eq!(starts.len(), hours.len(), "each hour once, in order");

    meter.readings().send(Reading::default()).await.unwrap();
    let deadline = tokio::time::Instant::now() + ahjo_testkit::timeout(Duration::from_secs(10));
    loop {
        let so_far = meter.hour().lock().unwrap().clone();
        if let Some(so_far) = so_far {
            assert_eq!(so_far.hour, now / 3_600_000 * 3_600_000);
            assert_eq!(so_far.minutes, 1);
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "no hour so far");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    std::fs::remove_dir_all(&machine.dir).unwrap();
}

/// A machine line of the records, `busy` microseconds into its counters.
fn machine_line(t: u64, busy: u64) -> String {
    serde_json::json!({"v": 1, "t": t,
        "wsl": {"total": 100, "available": 60, "swap_total": 0, "swap_free": 0},
        "cpu": {"busy_usec": busy, "total_usec": busy * 4},
        "pressure": {"not_measured": "x"}, "windows": {"not_measured": "x"},
        "gpu": {"not_measured": "x"}, "slices": {}, "disks": []})
    .to_string()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

const HOUR_MS: u64 = 3_600_000;

/// Two minutes in `hour` and two in the hour four later, on a day file of
/// their own: the machine asleep between.
fn two_hours_apart(records: &Path, hour: u64) {
    let dir = records.join("machine");
    std::fs::create_dir_all(&dir).unwrap();
    for (at, busy) in [
        (hour + 60_000, 1000),
        (hour + 120_000, 2000),
        (hour + 4 * HOUR_MS + 60_000, 3000),
        (hour + 4 * HOUR_MS + 120_000, 4000),
    ] {
        let day = ahjo_host::meter::hours::day(at);
        let path = dir.join(format!("{day}.jsonl"));
        let mut text = std::fs::read_to_string(&path).unwrap_or_default();
        text += &machine_line(at, busy);
        text.push('\n');
        std::fs::write(path, text).unwrap();
    }
}

/// Waits until the day file `hour` is in is compressed: a start does that
/// to days before yesterday on a thread that outlives the meter, and a file
/// it makes while a test removes the folder fails the removal.
async fn day_compressed(records: &Path, hour: u64) {
    let day = ahjo_host::meter::hours::day(hour);
    let plain = records.join("machine").join(format!("{day}.jsonl"));
    let deadline = tokio::time::Instant::now() + ahjo_testkit::timeout(Duration::from_secs(10));
    while plain.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "{} was never compressed",
            plain.display()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn kept_out(machine: &Machine) -> Vec<String> {
    machine
        .events
        .listen()
        .0
        .into_iter()
        .map(|e| e.text)
        .filter(|t| t.contains("kept out") || t.contains("could not work out"))
        .collect()
}

/// The hours `hours.jsonl` holds at this version: one line for each from
/// the records' first day to the hour the meter started in, none twice,
/// the asleep ones empty.
fn every_hour_once(hours: &[HourLoad], first: u64, before: u64) {
    let v = ahjo_host_contract::record::HOURS_VERSION;
    let starts: Vec<u64> = hours.iter().filter(|h| h.v == v).map(|h| h.hour).collect();
    let wanted: Vec<u64> = (first..before).step_by(HOUR_MS as usize).collect();
    assert_eq!(starts, wanted, "every hour once, in order, no holes");
}

/// Hours with nothing in them (the machine asleep) are written empty, so
/// the next start wants only what came after: nothing is worked out twice
/// and nothing kept out.
#[tokio::test(flavor = "multi_thread")]
async fn hours_asleep_are_written_once_and_never_wanted_again() {
    let machine = Machine::new("meter-asleep");
    let records = machine.settings.records.clone();
    let now = now_ms();
    let hour = (now - 2 * 86_400_000) / HOUR_MS * HOUR_MS;
    two_hours_apart(&records, hour);
    let first = hour / 86_400_000 * 86_400_000;
    let before = now / HOUR_MS * HOUR_MS;

    let meter = machine.start();
    let hours = machine
        .until::<HourLoad>("hours.jsonl", "the hours before the start", |lines| {
            lines.last().is_some_and(|h| h.hour + HOUR_MS == before)
        })
        .await;
    every_hour_once(&hours, first, before);
    let at = |h: u64| hours.iter().find(|x| x.hour == h).unwrap().minutes;
    assert_eq!(at(hour), 2);
    assert_eq!(at(hour + HOUR_MS), 0, "asleep, written empty");
    assert_eq!(at(hour + 4 * HOUR_MS), 2);
    day_compressed(&records, hour).await;
    drop(meter);

    // The next start: the day files are gone, so anything it worked out
    // again would come back empty. It wants only the hours after the last
    // written: none, or the hours begun since (empty, with no lines).
    std::fs::remove_dir_all(records.join("machine")).unwrap();
    let written = std::fs::read_to_string(records.join("hours.jsonl")).unwrap();
    let again = machine.start();
    let held = again.held();
    let deadline = tokio::time::Instant::now() + ahjo_testkit::timeout(Duration::from_secs(10));
    while held.lock().unwrap().working {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the start's fill never ended"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let now_before = now_ms() / HOUR_MS * HOUR_MS;
    drop(again);
    let after = std::fs::read_to_string(records.join("hours.jsonl")).unwrap();
    let added = after.strip_prefix(&written).expect("nothing written over");
    for line in added.lines() {
        let h: HourLoad = serde_json::from_str(line).unwrap();
        assert!(h.hour >= before && h.minutes == 0, "only hours begun since");
    }
    every_hour_once(&machine.lines::<HourLoad>("hours.jsonl"), first, now_before);
    assert!(kept_out(&machine).is_empty(), "{:?}", kept_out(&machine));
    std::fs::remove_dir_all(&machine.dir).unwrap();
}

/// Hours at an older version stay as they are; a start works every hour
/// out again at this one after them, in order, and keeps none out.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_version_works_the_hours_out_again_after_the_old() {
    let machine = Machine::new("meter-version");
    let records = machine.settings.records.clone();
    let now = now_ms();
    let hour = (now - 2 * 86_400_000) / HOUR_MS * HOUR_MS;
    two_hours_apart(&records, hour);
    let first = hour / 86_400_000 * 86_400_000;
    let before = now / HOUR_MS * HOUR_MS;
    // The older version's lines, the last one later than any at this.
    let old: String = [hour, hour + HOUR_MS, before - HOUR_MS]
        .iter()
        .map(|h| {
            let mut line = serde_json::to_value(ahjo_host::meter::hours::empty_hour(*h)).unwrap();
            line["v"] = 2.into();
            line["minutes"] = 60.into();
            format!("{line}\n")
        })
        .collect();
    std::fs::write(records.join("hours.jsonl"), &old).unwrap();

    let meter = machine.start();
    let hours = machine
        .until::<HourLoad>("hours.jsonl", "the hours at this version", |lines| {
            lines
                .last()
                .is_some_and(|h| h.v != 2 && h.hour + HOUR_MS == before)
        })
        .await;
    day_compressed(&records, hour).await;
    drop(meter);
    assert!(
        std::fs::read_to_string(records.join("hours.jsonl"))
            .unwrap()
            .starts_with(&old),
        "the old lines stay first, as they were"
    );
    every_hour_once(&hours, first, before);
    assert_eq!(
        hours
            .iter()
            .find(|h| h.v != 2 && h.hour == hour)
            .unwrap()
            .minutes,
        2
    );
    assert!(kept_out(&machine).is_empty(), "{:?}", kept_out(&machine));
    std::fs::remove_dir_all(&machine.dir).unwrap();
}

/// The most a job held stays on its later samples and on its end.
#[tokio::test(flavor = "multi_thread")]
async fn a_jobs_peak_is_on_its_later_samples_and_its_end() {
    let machine = Machine::new("meter-peak");
    let _meter = machine.start();
    let mut job = job_process(&machine.dir);
    let unit = "heavy-0f1e2d3c4b5a69788796a5b4c3d2e1f0.scope";
    let rel = format!("{MANAGER}/heavyjobs.slice/{unit}");
    machine.group(&rel, job.id());
    let holds = |anon: u64| {
        // Put in place whole, as the kernel gives it.
        let next = machine.dir.join("next.stat");
        std::fs::write(&next, format!("anon {anon}\nfile 9\nkernel 30\nshmem 5\n")).unwrap();
        std::fs::rename(&next, machine.root().join(&rel).join("memory.stat")).unwrap();
    };
    holds(70_000);
    machine
        .until::<GroupSample>("series", "the peak", |lines| {
            lines.iter().any(|s| s.held_peak == Some(70_035))
        })
        .await;
    holds(2_000);
    machine
        .until::<GroupSample>("series", "a lower sample with the peak", |lines| {
            lines
                .iter()
                .any(|s| s.anon == Measured::Value(2_000) && s.held_peak == Some(70_035))
        })
        .await;
    std::fs::remove_dir_all(machine.root().join(&rel)).unwrap();
    job.kill().unwrap();
    job.wait().unwrap();
    machine
        .until::<GroupEvent>("groups.jsonl", "its end with the peak", |lines| {
            lines
                .iter()
                .any(|l| matches!(l, GroupEvent::Ended(e) if e.held_peak == Some(70_035)))
        })
        .await;
}
