//! `ahjo host run` through the binary, with real processes.
//!
//! `systemd-run`, `systemctl` and the programs that tell of Windows and the
//! graphics card are shell scripts. The cgroup tree and the process table are
//! plain folders: a process is in a group while it has the group's fifo open,
//! which what it starts inherits, and a shell at its other end takes the
//! folder away once nobody has it.
#![cfg(target_os = "linux")]

use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read as _, Write as _};
use std::os::fd::AsRawFd as _;
use std::os::unix::ffi::OsStrExt as _;
use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use ahjo_host::history;
use ahjo_host_contract::claims::{
    Asked, ClaimClass, ClaimEvent, ClaimLine, EndedBy, FigureFrom, GpuNeed, JobMeasured,
};
use ahjo_host_contract::history::{HeavyList, JobOutcome, PastJob};
use ahjo_host_contract::record::Measured;
use ahjo_testkit::warden::Warden;
use inotify::{Inotify, WatchMask};
use serde_json::Value;

const GIB: u64 = 1 << 30;
const O_NONBLOCK: i32 = 0o4000;

/// Starts the binary with a place of its own in the made-up process table,
/// in the group `$GROUP`.
const ENTER: &str = r#"P="$D/proc/$$"; mkdir -p "$P"; ln -sf "/proc/$$/stat" "$P/stat"
printf '0::/%s\n' "${GROUP:-elsewhere.slice}" > "$P/cgroup"; exec "$@""#;

/// Puts its process in the unit's group, and becomes what comes after `--`.
const SYSTEMD_RUN: &str = r#"#!/bin/sh
printf '%s\n' "$@" > "$D/systemd-run-was-told"
while [ "$1" != -- ]; do
    case $1 in --unit=*) U=${1#--unit=} ;; esac
    shift
done
shift
[ ! -e "$D/no-scope" ] || exit 1
G="$D/cgroup/hostjobs.slice/$U"
mkfifo "$D/fifo-$U"
setsid sh -c 'cat "$1"; printf "populated 0\n" > "$2/events"
    mv "$2/events" "$2/cgroup.events"; mv "$2" "$3" && rm -r "$3"' \
    keeper "$D/fifo-$U" "$G" "$D/old-$U" < /dev/null > /dev/null 2>&1 &
exec 9> "$D/fifo-$U"
N="$D/new-$U"; mkdir "$N"
printf 'populated 1\n' > "$N/cgroup.events"; echo $$ > "$N/cgroup.procs"
printf 'anon %s\nshmem 0\nkernel 0\nfile_mapped 16777216\n' 268435456 > "$N/memory.stat"
echo 536870912 > "$N/memory.peak"; echo 16777216 > "$N/memory.swap.current"
printf 'max 0\noom_kill 0\n' > "$N/memory.events"
mv "$N" "$G"
[ ! -e "$D/no-gate" ] || { shift; set -- "$D/no-gate/there" "$@"; }
export GROUP="hostjobs.slice/$U"
exec "$@"
"#;

const SYSTEMCTL: &str = r#"#!/bin/sh
state=$(cat "$D/systemd" 2> /dev/null || echo running); echo "$state"; [ "$state" = running ]
"#;

/// In the job: `begin`, and a wait that never outlives the test's folder.
const PRELUDE: &str = r#"
begin() { echo "$HOST_CLAIM" > "$D/began"; }
wait_for() { while [ ! -e "$D/$1" ] && [ ! -e "$D/over" ] && [ -d "$D/state" ]; do sleep 0.01; done; }
"#;

struct Machine {
    dir: PathBuf,
    /// Ends the scripts, however the test ends.
    _over: Warden,
}

impl Machine {
    /// Its pool is 4 GiB.
    fn new(label: &str) -> Machine {
        let dir = ahjo_testkit::fresh_dir(&format!("host-run-{label}"));
        for folder in ["state", "bin", "home", "cgroup/hostjobs.slice", "proc"] {
            std::fs::create_dir_all(dir.join(folder)).unwrap();
        }
        let machine = Machine {
            _over: Warden::new(r#"touch "$1/over""#, &[dir.as_os_str()]),
            dir,
        };
        for own in ["self", "stat", "sys"] {
            symlink(
                Path::new("/proc").join(own),
                machine.dir.join("proc").join(own),
            )
            .unwrap();
        }
        let kib = |gib: u64| gib << 20;
        machine.put(
            "proc/meminfo",
            &format!(
                "MemTotal: {} kB\nMemAvailable: {} kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
                kib(32),
                kib(30)
            ),
        );
        machine.put("cgroup/cgroup.procs", "");
        machine.put("cgroup/hostjobs.slice/cgroup.events", "populated 0\n");
        machine.script("systemd-run", SYSTEMD_RUN);
        machine.script("systemctl", SYSTEMCTL);
        for file in ["groups.jsonl", "attribution.jsonl"] {
            machine.put(&format!("state/{file}"), "");
        }
        machine.settings("");
        let made = machine.ends(&["create"]);
        assert_eq!((made.code(), machine.said()), (Some(0), String::new()));
        machine
    }

    fn settings(&self, more: &str) {
        let dir = self.dir.display();
        self.put(
            "state/settings.toml",
            &format!(
                "slice = \"hostjobs.slice\"\npool_gib = 4\ncgroups = \"{dir}/cgroup\"\n\
                 proc = \"{dir}/proc\"\nlook_every_s = 0.05\nsample_every_s = 0.01\n{more}"
            ),
        );
    }

    fn put(&self, file: &str, text: &str) {
        std::fs::write(self.dir.join(file), text).unwrap();
    }

    /// One that another test's fork holds open for writing cannot be started,
    /// so another process writes it.
    fn script(&self, name: &str, text: &str) {
        let file = self.dir.join("bin").join(name);
        let written = Command::new("sh")
            .args(["-c", r#"printf %s "$1" > "$2"; chmod +x "$2""#, "sh", text])
            .arg(&file)
            .status();
        assert!(written.unwrap().success());
    }

    fn text(&self, file: &str) -> String {
        std::fs::read_to_string(self.dir.join(file)).unwrap_or_default()
    }

    fn said(&self) -> String {
        self.text("said")
    }

    /// `ahjo host <args>` by the program `ahjo`, with no state folder named.
    fn bare(&self, ahjo: &Path, args: &[&OsStr]) -> Command {
        let mut command = Command::new("sh");
        let path = std::env::var("PATH").unwrap();
        let said = File::options()
            .create(true)
            .append(true)
            .open(self.dir.join("said"));
        command
            .args(["-c", ENTER, "sh"])
            .arg(ahjo)
            .arg("host")
            .args(args)
            .env("D", &self.dir)
            .env("AHJO", ahjo)
            .env("ENTER", ENTER)
            .env("PATH", format!("{}/bin:{path}", self.dir.display()))
            .env("HOME", self.dir.join("home"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(said.unwrap());
        // What this test runs in is not to show in it.
        for name in [
            "GROUP",
            "HOST_CLAIM",
            "HOST_STATE",
            "CLAUDE_CODE_SESSION_ID",
            "CODEX_THREAD_ID",
            "FREEHAND_SESSION",
            "TMUX_PANE",
            "CARGO_HOME",
            "RUSTC_WRAPPER",
            "CARGO_BUILD_RUSTC_WRAPPER",
        ] {
            command.env_remove(name);
        }
        command
    }

    /// With this machine's state folder.
    fn command(&self, args: &[&str]) -> Command {
        let state = format!("--state={}", self.dir.join("state").display());
        let mut all = vec![args[0].as_ref(), OsStr::new(&state)];
        all.extend(args[1..].iter().map(OsStr::new));
        self.bare(Path::new(env!("CARGO_BIN_EXE_ahjo")), &all)
    }

    #[track_caller]
    fn ends(&self, args: &[&str]) -> ExitStatus {
        Run(self.command(args).spawn().unwrap()).ends()
    }

    /// The exit code of what `args` ask, and what it said.
    #[track_caller]
    fn told(&self, args: &[&str]) -> (Option<i32>, String) {
        let before = self.said().len();
        let status = self.ends(args);
        (status.code(), self.said()[before..].to_owned())
    }

    /// Runs a shell script as the job.
    fn start(&self, options: &[&str], script: &str) -> Run {
        let script = format!("{PRELUDE}{script}");
        let mut args = vec!["run"];
        args.extend(options);
        args.extend(["--", "sh", "-c", &script]);
        Run(self.command(&args).spawn().unwrap())
    }

    fn until_has(&self, file: &str) {
        until(file, || self.dir.join(file).exists());
    }

    fn until_said(&self, words: &str) {
        until(words, || self.said().contains(words));
    }

    /// Until the starter of the one job there is has read all it reads of it
    /// once from now on.
    fn until_measured(&self) {
        let unit = self.ledger()["granted"][0]["unit"]
            .as_str()
            .unwrap()
            .to_owned();
        let last = self
            .dir
            .join("cgroup/hostjobs.slice")
            .join(unit)
            .join("memory.events");
        let mut reads = Inotify::init().unwrap();
        reads.watches().add(last, WatchMask::CLOSE_NOWRITE).unwrap();
        reads.read_events_blocking(&mut [0; 4096]).unwrap();
    }

    fn ledger(&self) -> Value {
        serde_json::from_str(&self.text("state/ledger.json")).unwrap()
    }

    fn record(&self) -> Vec<ClaimLine> {
        let text = self.text("state/claims.jsonl");
        let lines = text.lines().map(serde_json::from_str);
        lines.collect::<Result<_, _>>().unwrap()
    }

    fn asked(&self) -> Vec<Asked> {
        let lines = self.record().into_iter();
        lines
            .filter_map(|line| match line.event {
                ClaimEvent::Asked(asked) => Some(*asked),
                _ => None,
            })
            .collect()
    }

    fn released(&self) -> Vec<(Option<i32>, Option<EndedBy>, Option<JobMeasured>)> {
        let lines = self.record().into_iter();
        lines
            .filter_map(|line| match line.event {
                ClaimEvent::Released {
                    exit,
                    ended_by,
                    measured,
                } => Some((exit, ended_by, measured)),
                _ => None,
            })
            .collect()
    }

    /// As a node whose meter saw none of them lists them.
    fn past_jobs(&self) -> Vec<PastJob> {
        let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as u64;
        let args = HeavyList::default();
        let records = self.dir.join("state");
        let listed = history::show(Some(&records), args, "n".into(), now);
        listed.unwrap().jobs
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        if std::thread::panicking() {
            eprintln!("said: {}", self.said());
        } else {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}

struct Run(Child);

impl Run {
    #[track_caller]
    fn ends(&mut self) -> ExitStatus {
        let mut status = None;
        until("ahjo to end", || {
            status = self.0.try_wait().unwrap();
            status.is_some()
        });
        status.unwrap()
    }

    fn send(&self, signal: &str) {
        let pid = self.0.id().to_string();
        let sent = Command::new("sh")
            .args(["-c", r#"kill -s "$1" "$2""#, "sh", signal, &pid])
            .status();
        assert!(sent.unwrap().success());
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[track_caller]
fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    let last = Instant::now() + ahjo_testkit::timeout(Duration::from_secs(60));
    while !is_so() {
        assert!(Instant::now() < last, "waited too long for {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

const MEASURED: JobMeasured = JobMeasured {
    held: Some(GIB / 4),
    touched: Some(GIB / 2),
    swap_and_mapped: Some(GIB / 32),
    hit_ceiling: false,
    killed_for_memory: false,
};

#[test]
fn a_job_runs_and_is_found_among_past_jobs_with_what_it_held() {
    let machine = Machine::new("job");
    let options = ["--memory", "2", "--kind", "build:app", "--all-cores"];
    let mut run = machine.start(&options, "begin; wait_for end; exit 7 # a-secret");
    machine.until_has("began");
    let granted = &machine.ledger()["granted"];
    let claim = granted[0]["claim"].as_str().unwrap().to_owned();
    assert_eq!(machine.text("began"), format!("{claim}\n"));
    let told = machine.text("systemd-run-was-told");
    for line in [
        "--slice=hostjobs.slice".to_owned(),
        format!("--unit=host-{claim}.scope"),
        format!("--property=MemoryMax={}", 2 * GIB),
        format!("--property=MemorySwapMax={}", 2 * GIB),
    ] {
        assert!(told.lines().any(|told| told == line), "{line} in {told}");
    }
    machine.until_measured();
    machine.put("end", "");
    assert_eq!(run.ends().code(), Some(7));
    assert_eq!(
        machine.said(),
        "ahjo host: sh starts: 2 GiB of memory is reserved for it, as asked for, and it may use \
         2 GiB at most\n\
         ahjo host: sh ended: declared 2 GiB, held 0.25 GiB, touched 0.5 GiB\n"
    );

    let asked = &machine.asked()[0];
    assert_eq!(asked.kind.as_deref(), Some("build:app"));
    assert_eq!(asked.class, Some(ClaimClass::Agent));
    let from = asked.applied_from.as_ref().unwrap();
    assert_eq!(from.wsl_ceiling, FigureFrom::Declared);
    assert_eq!(from.wsl_memory, FigureFrom::Declared);
    assert_eq!(from.windows_memory, FigureFrom::Default);
    let ended = (Some(7), Some(EndedBy::Itself), Some(MEASURED));
    assert_eq!(machine.released(), [ended]);
    assert!(!machine.text("state/claims.jsonl").contains("a-secret"));

    let [past] = &machine.past_jobs()[..] else {
        panic!("not one job");
    };
    assert_eq!((past.outcome, past.exit), (JobOutcome::Failed, Some(7)));
    assert_eq!(past.held_at_least, Measured::Value(GIB / 4));
    assert_eq!(past.touched, Measured::Value(GIB / 2));
    assert!(past.started_at.is_some() && past.ended_at.is_some());
}

/// A job is recorded with the folder of the project it was asked from.
#[test]
fn a_job_is_recorded_with_its_projects_folder() {
    let machine = Machine::new("folder");
    let project = machine.dir.join("garden/project");
    std::fs::create_dir_all(project.join(".beads")).unwrap();
    std::fs::write(project.join(".beads/metadata.json"), "{}").unwrap();
    let mut command = machine.command(&["run", "--memory=1", "--", "sh", "-c", "exit 0"]);
    let ended = Run(command.current_dir(&project).spawn().unwrap()).ends();
    assert_eq!(ended.code(), Some(0), "{}", machine.said());
    let folder = machine.asked().pop().unwrap().project_folder;
    assert_eq!(folder, Measured::Value(project.display().to_string()));
}

/// One that would never end by itself.
#[test]
fn a_service_is_told_to_stop_and_is_a_past_job_too() {
    let machine = Machine::new("service");
    let script = "trap 'exit 0' TERM; begin; wait_for never; exit 1";
    let mut run = machine.start(&["--hold=0.5", "--memory=1"], script);
    machine.until_has("began");
    machine.until_measured();
    run.send("TERM");
    assert_eq!(run.ends().code(), Some(0));
    assert!(
        machine
            .said()
            .contains("declared 0.5 GiB and at most 1 GiB, held")
    );
    let past = machine.past_jobs();
    assert_eq!(past.len(), 1);
    assert_eq!(past[0].outcome, JobOutcome::Done);
    assert_eq!(past[0].held_at_least, Measured::Value(GIB / 4));
}

#[test]
fn a_job_ended_by_a_signal_ends_ahjo_the_same_way() {
    use std::os::unix::process::ExitStatusExt as _;
    let machine = Machine::new("signal");
    let mut run = machine.start(&["--memory=1"], "kill -KILL $$");
    assert_eq!(run.ends().signal(), Some(9));
}

#[test]
fn a_job_the_kernel_killed_for_memory_is_said_and_listed_as_that() {
    let machine = Machine::new("oom");
    let script = r#"G="$D/cgroup/$GROUP"
        printf 'max 3\noom_kill 1\n' > "$G/new"; mv "$G/new" "$G/memory.events"
        begin; wait_for end; exit 137"#;
    let mut run = machine.start(&["--memory=1"], script);
    machine.until_has("began");
    machine.until_measured();
    machine.put("end", "");
    assert_eq!(run.ends().code(), Some(137));
    let said = machine.said();
    assert!(
        said.contains("held at least 0.25 GiB, touched at least 0.5 GiB. The kernel"),
        "{said}"
    );
    assert_eq!(machine.past_jobs()[0].outcome, JobOutcome::StoppedForMemory);
}

#[test]
fn without_a_state_folder_it_names_heavy() {
    let machine = Machine::new("none");
    let ahjo = Path::new(env!("CARGO_BIN_EXE_ahjo"));
    let args = ["run", "--memory", "1", "--", "touch"].map(OsStr::new);
    let ran = machine.dir.join("ran");
    let args = [&args[..], &[ran.as_os_str()]].concat();
    let status = Run(machine.bare(ahjo, &args).spawn().unwrap()).ends();
    assert_eq!(status.code(), Some(69));
    assert_eq!(
        machine.said(),
        "ahjo host: Without --state it is not known whose room to ask for: use heavy run, or \
         run_gpu_job.sh for the graphics card\n"
    );
    assert!(!ran.exists());
}

#[test]
fn a_wrong_command_line_is_refused_in_words_and_asks_for_nothing() {
    let machine = Machine::new("wrong");
    for (options, words) in [
        (
            &["--memory", "much"][..],
            "--memory much is not a size: write how many GiB",
        ),
        (&["--memory", "0"], "--memory 0 is not a size"),
        (&["--memory", "-1"], "--memory -1 is not a size"),
        (&["--memory", "NaN"], "--memory NaN is not a size"),
        (&["--memory", "inf"], "--memory inf is not a size"),
        (&["--memory", "9999999999"], "is not a size"),
        (&["--hold", "0"], "--hold 0 is not a size"),
        (
            &["--windows-memory", "4G"],
            "--windows-memory 4G is not a size",
        ),
        (&["--card", "half"], "write whole, or the GiB it needs"),
        (&["--card", "0"], "--card 0 is not a size"),
        (
            &["--hold", "2", "--memory", "1"],
            "--hold is more than --memory",
        ),
        (&["--class", "root"], "write user, agent or can-wait"),
        (&["--kind", "My Build"], "--kind My Build is none"),
        (&["--all-cores=no"], "--all-cores takes no value"),
        (&["--memory"], "--memory needs a value"),
        (&["--cores", "4"], "--cores is no option"),
        (&["make"], "make is no option: write -- before the command"),
    ] {
        let mut args = vec!["run"];
        args.extend(options);
        args.extend(["--", "true"]);
        let (code, said) = machine.told(&args);
        assert_eq!(code, Some(2), "{options:?}: {said}");
        assert!(said.contains(words), "{options:?}: {said}");
        assert!(said.contains("\nusage: ahjo host run"), "{said}");
    }
    for args in [&["run", "--memory", "1"][..], &["run", "--"]] {
        let (code, said) = machine.told(args);
        assert_eq!(code, Some(2));
        assert!(
            said.contains("There is no command: write it after --"),
            "{said}"
        );
    }
    let mut agents = machine.command(&["run", "--class=user", "--", "true"]);
    let mut agents = Run(agents.env("CODEX_THREAD_ID", "a").spawn().unwrap());
    assert_eq!(agents.ends().code(), Some(2));
    machine.until_said("--class user is for what the user starts");
    assert_eq!(machine.asked(), []);

    // The user may, and an agent is an agent unless it says otherwise.
    assert_eq!(
        machine
            .ends(&["run", "--class", "user", "--memory", "1", "--", "true"])
            .code(),
        Some(0)
    );
    assert_eq!(machine.asked()[0].class, Some(ClaimClass::User));
}

#[test]
fn what_cannot_be_read_or_is_heavys_is_refused_and_starts_nothing() {
    let machine = Machine::new("settings");
    let run = ["run", "--memory", "1", "--", "true"];
    let set = |from: &str, to: &str| {
        machine.settings("");
        let text = machine.text("state/settings.toml").replace(from, to);
        machine.put("state/settings.toml", &text);
    };
    for (from, to, words) in [
        ("hostjobs.slice\"", "heavyjobs.slice\"", "slice is heavy's"),
        (
            "hostjobs.slice\"",
            "a.slice/heavyjobs-host.slice\"",
            "slice is heavy's",
        ),
        ("hostjobs.slice\"", "wisqi.slice\"", "slice is heavy's"),
        (
            "hostjobs.slice\"",
            "/hostjobs.slice\"",
            "not a path below the cgroup root",
        ),
        ("pool_gib = 4", "", "pool_gib"),
        ("pool_gib = 4", "pool_gib = -4", "pool_gib is not a size"),
        ("pool_gib", "pool_gb", "pool_gb"),
    ] {
        set(from, to);
        let (code, said) = machine.told(&run);
        assert_eq!(code, Some(69), "{to}: {said}");
        assert!(said.contains(words), "{to}: {said}");
        assert_eq!(machine.told(&["create"]).0, Some(1));
    }
    machine.settings("");
    let (code, said) = machine.told(&["create"]);
    assert_eq!(code, Some(1), "{said}");
    machine.put("state/ledger.json", "{");
    assert_eq!(machine.told(&run).0, Some(69));
    assert_eq!(machine.text("state/ledger.json"), "{");
    std::fs::remove_file(machine.dir.join("state/ledger.json")).unwrap();
    let (code, said) = machine.told(&run);
    assert_eq!(code, Some(69));
    assert!(said.contains("ahjo host create makes a new one"), "{said}");
    assert!(!machine.dir.join("state/ledger.json").exists());
}

#[test]
fn a_job_that_can_never_fit_is_told_its_numbers() {
    let machine = Machine::new("never");
    let (code, said) = machine.told(&["run", "--memory", "4.5", "--", "true"]);
    assert_eq!(code, Some(75));
    assert_eq!(
        said,
        "ahjo host: true can never fit: it may use 4.5 GiB of memory, and all jobs together have \
         4 GiB. Trying again will not help: ask for less\n"
    );
}

#[test]
fn a_build_is_refused_while_the_disk_is_nearly_full() {
    let machine = Machine::new("disk");
    // No disk has as much free.
    machine.settings("disk_floor_gib = 1000000\n");
    let (code, said) = machine.told(&["run", "--memory=1", "--all-cores", "--", "true"]);
    assert_eq!(code, Some(75), "{said}");
    assert!(
        said.starts_with("ahjo host: true was not started: the disk it is started on has "),
        "{said}"
    );
    assert!(
        said.contains("a build needs 1000000 GiB to begin"),
        "{said}"
    );
    assert_eq!(machine.ledger()["granted"], serde_json::json!([]));
    // What is no build goes on, and so does a build inside a job.
    let script =
        r#"cd /; sh -c "$ENTER" sh "$AHJO" host run --memory=1 --all-cores -- sh -c 'exit 5'"#;
    let args = ["run", "--memory=2", "--", "sh", "-c", script];
    assert_eq!(machine.told(&args).0, Some(5));
}

#[test]
fn a_job_that_waits_says_why_and_one_that_takes_the_whole_pool_says_so() {
    let machine = Machine::new("waits");
    let mut first = machine.start(&[], "begin; wait_for end");
    machine.until_has("began");
    machine.until_said(
        "ahjo host: sh reserves all of the memory for jobs, so no other job starts beside it. \
         Give --memory the GiB it needs at most, and others can\n",
    );
    machine.until_said("4 GiB of memory is reserved for it, as nothing is known of such jobs");
    let mut second = machine.start(&["--memory=1.5"], "exit 3");
    machine.until_said(
        "ahjo host: sh waits: it needs 1.5 GiB of the memory for jobs, which has 0 GiB free\n",
    );
    machine.put("end", "");
    assert_eq!(first.ends().code(), Some(0));
    assert_eq!(second.ends().code(), Some(3));
    assert_eq!(machine.said().matches("waits:").count(), 1);
    assert!(machine.said().contains("declared nothing, held"));
}

#[test]
fn a_job_that_did_not_start_ends_with_125_and_is_recorded_as_that() {
    let not_started = (None, Some(EndedBy::NotStarted), None);
    for broken in ["no-scope", "no-gate"] {
        let machine = Machine::new(broken);
        machine.put(broken, "");
        let (code, said) = machine.told(&["run", "--memory=1", "--", "true"]);
        assert_eq!(code, Some(125), "{said}");
        assert!(
            said.contains("The job was not started: its scope or its gate"),
            "{said}"
        );
        assert_eq!(machine.released(), [not_started]);
        assert_eq!(machine.ledger()["granted"], serde_json::json!([]));
    }
}

#[test]
fn a_systemd_that_starts_nothing_is_found_before_the_wait() {
    let machine = Machine::new("systemd");
    machine.put("systemd", "offline");
    let (code, said) = machine.told(&["run", "--memory=1", "--", "true"]);
    assert_eq!(code, Some(125));
    assert_eq!(
        said,
        "ahjo host: No job can be started now: the user's systemd says it is offline\n"
    );
    assert_eq!(machine.asked(), []);
    // Units still start after a boot, or one has failed: nothing to a job.
    for state in ["starting", "degraded"] {
        machine.put("systemd", state);
        let (code, said) = machine.told(&["run", "--memory=1", "--", "true"]);
        assert_eq!(code, Some(0), "{state}: {said}");
    }
}

/// The inner one names no state folder: the job was told of it.
#[test]
fn a_job_in_a_job_uses_its_room_and_asks_for_none() {
    let machine = Machine::new("nested");
    let script = r#"cd /; sh -c "$ENTER" sh "$AHJO" host run --memory "$1" -- sh -c 'echo "$HOST_CLAIM"; exit 5' > "$D/inner""#;
    let outer = |inner: &str| {
        let args = ["run", "--memory=2", "--", "sh", "-c", script, "sh", inner];
        machine.told(&args)
    };
    assert_eq!(outer("1").0, Some(5));
    assert_eq!(machine.asked().len(), 1);
    let claim = &machine.record()[0].claim;
    assert_eq!(machine.text("inner"), format!("{claim}\n"));
    let (code, said) = outer("3");
    assert_eq!(code, Some(75), "{said}");
    assert_eq!(machine.asked().len(), 2);
}

/// Runs `ahjo host change <its words>` in the job's group, and says how each
/// ended.
const CHANGES: &str = r#"
change() { sh -c "$ENTER" sh "$AHJO" host change "$@"; echo "$? $*" >> "$D/changes"; }
"#;

#[test]
fn a_job_changes_its_room_from_inside_and_is_told_what_it_has() {
    let machine = Machine::new("change");
    let script = "begin; change --hold=3; change --wait --hold 0.5; change --hold 4.5
        change --hold 4; wait_for end";
    let mut job = machine.start(&["--hold=1", "--memory=4"], &format!("{CHANGES}{script}"));
    until("four changes", || {
        machine.text("changes").lines().count() == 4
    });
    assert_eq!(
        machine.text("changes"),
        "0 --hold=3\n0 --wait --hold 0.5\n75 --hold 4.5\n0 --hold 4\n"
    );
    let said = machine.said();
    for words in [
        "ahjo host: This job now has 3 GiB of memory reserved, and none of the graphics card\n",
        "ahjo host: This job now has 0.5 GiB of memory reserved",
        "ahjo host: This job may use 4 GiB at most, so 4.5 GiB cannot be reserved for it",
    ] {
        assert!(said.contains(words), "{said}");
    }
    assert_eq!(machine.asked().len(), 1, "it is one claim");
    let past = machine.past_jobs();
    assert_eq!(past[0].reserved_memory, Some(4 * GIB));
    machine.put("end", "");
    assert_eq!(job.ends().code(), Some(0));
    assert_eq!(machine.released()[0].0, Some(0));
}

#[test]
fn a_change_waits_only_when_it_is_told_to() {
    let machine = Machine::new("change-waits");
    let mut other = machine.start(&["--memory=2"], "begin; wait_for end");
    machine.until_has("began");
    let script = "change --hold 3; change --hold 3 --wait";
    let options = ["--hold=2", "--memory=4"];
    let mut job = machine.start(&options, &format!("{CHANGES}{script}"));
    machine.until_said(
        "ahjo host: The change waits: it needs 1 GiB more of the memory for jobs, which has 0 \
         GiB free\n",
    );
    assert_eq!(machine.text("changes"), "75 --hold 3\n");
    assert!(machine.said().contains(
        "ahjo host: This job keeps the room it has: there is not more for it yet, it needs 1 \
         GiB more of the memory for jobs, which has 0 GiB free. With --wait it waits for that\n"
    ));
    machine.put("end", "");
    assert_eq!(other.ends().code(), Some(0));
    assert_eq!(job.ends().code(), Some(0));
    assert_eq!(machine.text("changes"), "75 --hold 3\n0 --hold 3 --wait\n");
}

#[test]
fn a_change_outside_a_job_or_wrongly_written_changes_nothing() {
    let machine = Machine::new("change-wrong");
    let ahjo = Path::new(env!("CARGO_BIN_EXE_ahjo"));
    let tells = |args: &[&str], state: Option<PathBuf>| {
        let args: Vec<&OsStr> = ["change"].iter().chain(args).map(OsStr::new).collect();
        let mut command = machine.bare(ahjo, &args);
        command.envs(state.map(|state| ("HOST_STATE", state)));
        let before = machine.said().len();
        let status = Run(command.spawn().unwrap()).ends();
        (status.code(), machine.said()[before..].to_owned())
    };
    for (args, words) in [
        (
            &[][..],
            "Say what the job is to have, with --hold or --card",
        ),
        (&["--hold", "0"], "--hold 0 is not a size"),
        (&["--card", "whole"], "--card whole is not a size"),
        (&["--hold=1", "--wait=5"], "--wait takes no value"),
        (&["--memory", "1"], "--memory is no option of it"),
    ] {
        let (code, said) = tells(args, None);
        assert_eq!(code, Some(2), "{said}");
        assert!(said.contains(words), "{said}");
        assert!(said.contains("usage: ahjo host change"), "{said}");
    }
    let (code, said) = tells(&["--hold=1"], None);
    assert_eq!(code, Some(69), "{said}");
    assert!(said.contains("runs in no job"), "{said}");
    let (code, said) = tells(&["--hold=1"], Some(machine.dir.join("state")));
    assert_eq!(code, Some(69), "{said}");
    assert!(said.contains("This runs in no job"), "{said}");
    assert_eq!(machine.record(), []);
}

#[test]
fn a_change_for_a_card_nobody_can_ask_is_refused() {
    let machine = Machine::new("change-card");
    let script = format!("{CHANGES}change --card 1; change --card 0");
    let mut job = machine.start(&["--memory=1"], &script);
    assert_eq!(job.ends().code(), Some(0));
    assert_eq!(machine.text("changes"), "75 --card 1\n0 --card 0\n");
    assert!(machine.said().contains("names no card,"));
}

/// As what a job starts through heavy: it has the variables and not the room.
#[test]
fn a_state_folder_from_the_environment_counts_only_inside_a_job() {
    let machine = Machine::new("variable");
    let mut job = machine.start(&["--memory=1"], "begin; wait_for end");
    machine.until_has("began");
    let ahjo = Path::new(env!("CARGO_BIN_EXE_ahjo"));
    let ran = machine.dir.join("ran");
    let args = ["run", "--memory", "1", "--", "touch"].map(OsStr::new);
    let args = [&args[..], &[ran.as_os_str()]].concat();
    let mut outside = machine.bare(ahjo, &args);
    outside
        .env("HOST_STATE", machine.dir.join("state"))
        .env("HOST_CLAIM", machine.text("began").trim());
    let before = machine.said().len();
    let status = Run(outside.spawn().unwrap()).ends();
    assert_eq!(status.code(), Some(69));
    let said = machine.said()[before..].to_owned();
    assert!(said.contains("use heavy run"), "{said}");
    assert!(!ran.exists());
    assert_eq!(machine.asked().len(), 1);
    machine.put("end", "");
    assert_eq!(job.ends().code(), Some(0));
}

#[test]
fn a_need_whose_program_is_not_named_is_refused_at_once() {
    let machine = Machine::new("unnamed");
    for (option, setting) in [("--windows-memory=1", "windows"), ("--card=whole", "card")] {
        let (code, said) = machine.told(&["run", "--memory=1", option, "--", "true"]);
        assert_eq!(code, Some(75), "{said}");
        let words = format!("state/settings.toml names no {setting},");
        assert!(said.contains(&words), "{said}");
    }
    let (code, said) = machine.told(&["run", "--memory=1", "--", "/c/bin/cargo.exe"]);
    assert_eq!(code, Some(75), "{said}");
    let words = "Windows' memory for cargo.exe cannot be given";
    assert!(said.contains(words), "{said}");
    assert_eq!(machine.asked(), []);
}

#[test]
fn a_windows_program_inside_a_job_needs_that_the_job_has_as_much_of_windows() {
    let machine = Machine::new("exe");
    machine.script("windows", "#!/bin/sh\necho '33554432 16777216'\n");
    machine.script("tool.exe", "#!/bin/sh\nexit 7\n");
    let dir = machine.dir.display();
    machine.settings(&format!("windows = \"{dir}/bin/windows\"\n"));
    for memory in ["", "--memory 1"] {
        let inside =
            format!(r#"cd /; sh -c "$ENTER" sh "$AHJO" host run {memory} -- "$D/bin/tool.exe""#);
        for (options, code) in [
            (&["--memory=1"][..], 75),
            (&["--memory=1", "--windows-memory=1"], 7),
        ] {
            let mut job = machine.start(options, &inside);
            assert_eq!(job.ends().code(), Some(code), "{}", machine.said());
        }
    }
    machine.until_said("needs more Windows memory than the job it runs in has");
    let alone = format!("{dir}/bin/tool.exe");
    let status = machine.ends(&["run", "--memory=1", "--", &alone]);
    assert_eq!(status.code(), Some(7));
    machine.until_said("1 GiB of Windows' memory");
}

#[test]
fn a_job_other_programs_leave_no_room_for_is_told_what_would_help() {
    let machine = Machine::new("others");
    // In MiB: 16 GiB, of which 2.5 are free.
    machine.script("card", "#!/bin/sh\necho '16384, 2560'\n");
    machine.settings(&format!(
        "front_after_s = 0.1\nrepeat_every_s = 0.05\ncard = \"{}/bin/card\"\n\
         card_headroom_gib = 0.5\n",
        machine.dir.display()
    ));
    let (code, said) = machine.told(&["run", "--memory=1", "--card=6", "--", "true"]);
    assert_eq!(code, Some(75), "{said}");
    let words = "running: it needs 6 GiB of the graphics card, and only 2 GiB would be free for \
                 it beside the 0.5 GiB that always stay free. It may once";
    assert!(said.contains(words), "{said}");

    let kib = |gib: u64| gib << 20;
    machine.put(
        "proc/meminfo",
        &format!(
            "MemTotal: {} kB\nMemAvailable: {} kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n",
            kib(32),
            kib(10)
        ),
    );
    let (code, said) = machine.told(&["run", "--memory=3", "--", "true"]);
    assert_eq!(code, Some(75), "{said}");
    let words = "ahjo host: true does not fit now, even with no other job of Host's running: it \
                 needs 3 GiB of WSL's memory beside the 8 GiB that always stay free, and only \
                 10 GiB would be free in all. It may once other programs are closed, or if you \
                 ask for less\n";
    assert!(said.ends_with(words), "{said}");
    assert!(!said.contains("Trying again will not help"), "{said}");
}

/// Its reader keeps the pipe open and takes nothing from it.
#[test]
fn a_starter_nobody_reads_ends_when_told_and_gives_its_room_back() {
    let machine = Machine::new("unread");
    let (mut unread, full) = std::io::pipe().unwrap();
    // Opened anew, so that the starter's own end still waits when it is full.
    let mut filler = File::options()
        .write(true)
        .custom_flags(O_NONBLOCK)
        .open(format!("/proc/self/fd/{}", full.as_raw_fd()))
        .unwrap();
    let mut filled = 0;
    for size in [4096, 1] {
        while let Ok(more) = filler.write(&vec![b'.'; size]) {
            filled += more;
        }
    }
    drop(filler);
    let mut command = machine.command(&["run", "--memory=1", "--", "true"]);
    command.stderr(full.try_clone().unwrap());
    let mut run = Run(command.spawn().unwrap());
    drop(command);
    // It has its room, and says so.
    until("room", || {
        let granted = machine.ledger()["granted"].clone();
        granted
            .as_array()
            .is_some_and(|granted| !granted.is_empty())
    });
    assert!(run.0.try_wait().unwrap().is_none());
    run.send("TERM");
    run.ends();
    assert_eq!(machine.ledger()["granted"], serde_json::json!([]));

    // One that is read late loses nothing.
    let mut command = machine.command(&["run", "--memory=1", "--", "true"]);
    command.stderr(full.try_clone().unwrap());
    let mut late = Run(command.spawn().unwrap());
    drop(command);
    until("room again", || {
        let record = machine.text("state/claims.jsonl");
        record.matches(r#""event":"granted""#).count() == 2
    });
    drop(full);
    let mut said = Vec::new();
    unread.read_to_end(&mut said).unwrap();
    assert_eq!(late.ends().code(), Some(0));
    let said = String::from_utf8(said.split_off(filled)).unwrap();
    assert!(said.starts_with("ahjo host: true starts:"), "{said}");
    assert!(said.contains("\nahjo host: true ended:"), "{said}");
}

#[test]
fn a_jobs_arguments_need_not_be_text() {
    let machine = Machine::new("bytes");
    let odd = OsStr::from_bytes(b"\xff-odd");
    let mut run = machine.command(&["run", "--memory=1", "--", "sh", "-c"]);
    run.args([
        OsStr::new(r#"printf %s "$1" > "$D/given""#),
        OsStr::new("sh"),
        odd,
    ]);
    assert_eq!(Run(run.spawn().unwrap()).ends().code(), Some(0));
    let given = std::fs::read(machine.dir.join("given")).unwrap();
    assert_eq!(given, odd.as_bytes());

    let mut node = machine.bare(Path::new(env!("CARGO_BIN_EXE_ahjo")), &[odd]);
    assert_eq!(Run(node.spawn().unwrap()).ends().code(), Some(2));
    machine.until_said("is not UTF-8");
}

#[test]
fn the_programs_host_asks_leave_the_callers_input_to_the_job() {
    let machine = Machine::new("input");
    for (name, answer) in [("windows", "33554432 16777216"), ("card", "16384, 14000")] {
        let script = format!(
            "#!/bin/sh\nreadlink /proc/$$/fd/0 >> \"$D/inputs\"; cat >> \"$D/inputs\"; echo '{answer}'\n"
        );
        machine.script(name, &script);
    }
    let dir = machine.dir.display();
    machine.settings(&format!(
        "windows = \"{dir}/bin/windows\"\ncard = \"{dir}/bin/card\"\n"
    ));
    machine.put("input", "for the job\n");
    let options = ["--memory=1", "--windows-memory=2", "--card=6"];
    let mut args = vec!["run"];
    args.extend(options);
    args.extend(["--", "sh", "-c", r#"cat > "$D/given""#]);
    let mut run = machine.command(&args);
    run.stdin(File::open(machine.dir.join("input")).unwrap());
    assert_eq!(Run(run.spawn().unwrap()).ends().code(), Some(0));
    assert_eq!(machine.text("given"), "for the job\n");
    let inputs = machine.text("inputs");
    assert!(inputs.lines().count() >= 2, "{inputs}");
    assert!(inputs.lines().all(|input| input == "/dev/null"), "{inputs}");
    assert!(
        machine
            .said()
            .contains("2 GiB of Windows' memory, 6 GiB of the graphics card\n")
    );
    let asked = &machine.asked()[0];
    assert_eq!(asked.declared.gpu, Some(GpuNeed::Memory(6 * GIB)));
}

/// As WSL does for `powershell.exe` in a session of its own service.
const STARTS_ON_ITS_DRIVE: &str = r#"#!/bin/sh
[ "$PWD" = "$D/bin" ] || { echo "powershell.exe: Invalid argument" >&2; exit 1; }
echo '33554432 5242880'
"#;

#[test]
fn windows_is_read_from_its_own_drive_and_its_floor_holds() {
    let machine = Machine::new("drive");
    machine.script("windows", STARTS_ON_ITS_DRIVE);
    let windows = format!("windows = \"{}/bin/windows\"\n", machine.dir.display());
    machine.settings(&windows);
    let (code, said) = machine.told(&["run", "--memory=1", "--", "true"]);
    assert_eq!(code, Some(0), "{said}");
    assert!(
        !said.contains("waits") && !said.contains("not read"),
        "{said}"
    );

    // It has 5 GiB free.
    machine.settings(&format!("{windows}windows_floor_gib = 6\n"));
    let mut run = machine.start(&["--memory=1"], "true");
    machine.until_said("waits: Windows needs 6 GiB free");
    run.send("TERM");
    run.ends();
}

#[test]
fn a_new_binary_in_its_place_stops_no_job_that_runs_or_waits() {
    let machine = Machine::new("upgrade");
    let ahjo = machine.dir.join("bin/ahjo");
    // Copied by another process, as the scripts are written.
    let put = |from: &str, to: &Path| {
        let copied = Command::new("cp").arg(from).arg(to).status();
        assert!(copied.unwrap().success());
        let is_program = std::fs::metadata(to).unwrap().permissions().mode() & 0o100 != 0;
        assert!(is_program);
    };
    put(env!("CARGO_BIN_EXE_ahjo"), &ahjo);
    let state = format!("--state={}", machine.dir.join("state").display());
    let start = |script: &str| {
        let script = format!("{PRELUDE}{script}");
        let args = ["run", &state, "--memory=3", "--", "sh", "-c", &script].map(OsStr::new);
        Run(machine.bare(&ahjo, &args).spawn().unwrap())
    };
    let mut runs = start("begin; wait_for end; exit 3");
    machine.until_has("began");
    let mut waits = start("echo > \"$D/second\"; exit 4");
    machine.until_said("sh waits:");
    let new = machine.dir.join("new");
    put("/bin/false", &new);
    std::fs::rename(&new, &ahjo).unwrap();
    machine.put("end", "");
    assert_eq!(runs.ends().code(), Some(3));
    assert_eq!(waits.ends().code(), Some(4));
    assert!(machine.dir.join("second").exists());
    let exits: Vec<_> = machine.released().into_iter().map(|r| (r.0, r.1)).collect();
    let itself = Some(EndedBy::Itself);
    assert_eq!(exits, [(Some(3), itself), (Some(4), itself)]);
}

#[test]
fn a_broken_ledger_is_repaired_while_its_jobs_run() {
    let machine = Machine::new("repair");
    let mut first = machine.start(&["--memory=2"], "begin; wait_for end; exit 3");
    machine.until_has("began");
    machine.until_measured();
    let claim = machine.text("began").trim().to_owned();
    let mut waits = machine.start(&["--memory=3"], "exit 0");
    machine.until_said("sh waits:");
    machine.put("state/ledger.json", "{\"version\":5,");
    assert_eq!(waits.ends().code(), Some(69));
    let state = machine.dir.join("state");
    machine.until_said(&format!("ahjo host repair --state {}", state.display()));

    let (code, said) = machine.told(&["repair", "--now"]);
    assert_eq!(code, Some(2));
    assert!(
        said.contains("usage: ahjo host repair --state folder"),
        "{said}"
    );
    let (code, said) = machine.told(&["repair"]);
    assert_eq!(code, Some(0), "{said}");
    let mut lines = said.lines();
    let first_line = lines.next().unwrap();
    let kept = first_line
        .strip_prefix("ahjo host: Host's ledger is made again. The broken one is kept as ")
        .unwrap();
    assert_eq!(std::fs::read_to_string(kept).unwrap(), "{\"version\":5,");
    let rest: Vec<&str> = lines.collect();
    assert_eq!(
        rest,
        [
            format!("ahjo host: sh runs on and keeps 2 GiB of memory (host-{claim}.scope)"),
            "ahjo host: Lost: the requests that waited, and the jobs that had room but had not \
             begun. Each ends with exit code 69 or 125: start it again"
                .into(),
        ]
    );
    let (code, said) = machine.told(&["repair"]);
    assert_eq!(code, Some(1));
    assert!(said.contains("can be read and is not broken"), "{said}");

    assert_eq!(
        machine.ends(&["run", "--memory=2", "--", "true"]).code(),
        Some(0)
    );
    machine.put("end", "");
    assert_eq!(first.ends().code(), Some(3));
    let ended = (Some(3), Some(EndedBy::Itself), Some(MEASURED));
    assert_eq!(machine.released().last(), Some(&ended));
}

/// Whoever else gives out this machine's room looks for settings.toml alone.
#[test]
fn host_is_in_charge_from_its_settings_on_until_it_is_closed() {
    let machine = Machine::new("open-close");
    let state = machine.dir.join("state");
    let names = || {
        let entries = std::fs::read_dir(&state).unwrap();
        let mut names: Vec<String> = entries
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .filter(|name| name.starts_with("ledger.") || name.starts_with("settings."))
            .collect();
        names.sort();
        names
    };
    let (code, said) = machine.told(&["close"]);
    assert_eq!(code, Some(0), "{said}");
    let aside = names();
    let [ledger, lock, settings] = &aside[..] else {
        panic!("{aside:?}")
    };
    assert!(ledger.starts_with("ledger.closed-") && ledger.ends_with(".json"));
    assert!(settings.starts_with("settings.closed-") && settings.ends_with(".toml"));
    assert_eq!(lock, "ledger.lock");
    assert_eq!(machine.ends(&["run", "--", "true"]).code(), Some(69));

    let from = format!("--settings={}", state.join(settings).display());
    // As a process killed before it put the settings in place leaves it.
    std::fs::copy(state.join(ledger), state.join("ledger.json")).unwrap();
    let (code, said) = machine.told(&["create", &from]);
    assert_eq!((code, said.as_str()), (Some(0), ""));
    assert_eq!(
        std::fs::read(state.join("settings.toml")).unwrap(),
        std::fs::read(state.join(settings)).unwrap()
    );
    assert_eq!(
        machine.ends(&["run", "--memory=1", "--", "true"]).code(),
        Some(0)
    );
    let (code, said) = machine.told(&["create", &from]);
    assert_eq!(code, Some(1));
    assert!(said.contains("settings.toml is there"), "{said}");

    // As one killed before it put them aside leaves it.
    std::fs::remove_file(state.join("ledger.json")).unwrap();
    assert_eq!(machine.ends(&["close"]).code(), Some(0));
    assert!(!state.join("settings.toml").exists());
}

#[test]
fn it_is_not_closed_while_anything_would_be_lost() {
    let machine = Machine::new("close-refused");
    let refused = |words: &str| {
        let before = machine.text("state/settings.toml");
        let (code, said) = machine.told(&["close"]);
        assert_eq!(code, Some(1), "{said}");
        assert!(said.contains("Host goes on giving out room here"), "{said}");
        assert!(said.contains(words), "{said}");
        assert_eq!(machine.text("state/settings.toml"), before);
        machine.ledger();
    };
    let mut job = machine.start(&["--memory=3"], "begin; wait_for end");
    machine.until_has("began");
    refused("1 job has room");
    let mut waits = machine.start(&["--memory=2"], "exit 0");
    machine.until_said("sh waits:");

    let mut asks = machine.command(&["room"]);
    let out = asks.stdout(Stdio::piped()).output().unwrap();
    assert_eq!(out.status.code(), Some(0));
    let room = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = room.lines().collect();
    assert_eq!(
        lines[0],
        "3 GiB of the 4 GiB of memory for jobs is reserved"
    );
    assert!(lines[1].starts_with("sh ("), "{room}");
    assert!(lines[1].contains(") has 3 GiB of memory, for "), "{room}");
    assert!(lines[2].contains(") waits for 2 GiB of memory, since "));
    assert!(
        lines[2].ends_with(": the memory for jobs is taken"),
        "{room}"
    );
    assert_eq!(lines.len(), 3);

    machine.put("end", "");
    assert_eq!(job.ends().code(), Some(0));
    assert_eq!(waits.ends().code(), Some(0));

    let (code, said) = machine.told(&["reserve", "--card=whole"]);
    assert_eq!(
        (code, said.as_str()),
        (
            Some(0),
            "ahjo host: The user keeps the whole graphics card\n"
        )
    );
    refused("the user keeps the graphics card");
    assert_eq!(machine.ends(&["reserve", "--none"]).code(), Some(0));

    machine.put("cgroup/hostjobs.slice/cgroup.events", "populated 1\n");
    refused("jobs run in");
    machine.put("cgroup/hostjobs.slice/cgroup.events", "populated 0\n");
    assert_eq!(machine.ends(&["close"]).code(), Some(0));
}

#[test]
fn what_the_user_keeps_is_said_once_and_as_a_size() {
    let machine = Machine::new("reserve-wrong");
    for (args, words) in [
        (&["reserve"][..], "with --card or --none"),
        (
            &["reserve", "--card=6", "--none"],
            "once, with --card or --none",
        ),
        (&["reserve", "--card=0"], "--card 0 is not a size"),
        (&["reserve", "--none=1"], "--none takes no value"),
        (&["room", "--card=1"], "--card is no option of it"),
    ] {
        let (code, said) = machine.told(args);
        assert_eq!(code, Some(2), "{said}");
        assert!(said.contains(words), "{said}");
        assert!(
            said.contains(&format!("usage: ahjo host {}", args[0])),
            "{said}"
        );
    }
    assert_eq!(machine.ledger()["card_reserved"], Value::Null);
}

#[test]
fn its_help_needs_no_node() {
    let help = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ahjo"));
        command.env("XDG_CONFIG_HOME", "/home/user/.config");
        let out = command.args(args).output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap()
    };
    for verb in ahjo::HOST_VERBS {
        let mut args: Vec<&str> = verb.split(' ').collect();
        args.push("--help");
        assert!(help(&args).starts_with(&format!("usage: ahjo {verb}")));
    }
    // A command's own help is the command's to give.
    let words = help(&["host", "run", "--help", "--", "sh"]);
    assert!(words.contains("Use heavy run"));
}
