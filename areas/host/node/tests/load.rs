//! The machine's load hour by hour, worked out from records written here
//! as the meter writes them, and read back as `load_show` reads it. The
//! journal is a script; nothing of the machine's own is read.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use ahjo_host::load::Load;
use ahjo_host::meter::hours;
use ahjo_host_contract::commands::LoadShow;
use ahjo_host_contract::record::{HourLoad, LoadGroup};
use serde_json::{Value, json};

const GIB: u64 = 1 << 30;
const MINUTE: u64 = 60_000;
const HOUR: u64 = 3_600_000;
/// 2026-12-14 06:00 UTC.
const HOUR0: u64 = 1_797_228_000_000;

struct Records {
    dir: PathBuf,
}

impl Records {
    fn new(label: &str) -> Records {
        let dir = ahjo_testkit::fresh_dir(label);
        std::fs::create_dir_all(dir.join("series")).unwrap();
        std::fs::create_dir_all(dir.join("machine")).unwrap();
        Records { dir }
    }

    fn add(&self, file: &str, line: Value) {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join(file))
            .unwrap();
        writeln!(f, "{line}").unwrap();
    }

    fn group(&self, group: &str, path: &str, harness: Option<&str>, at: u64) {
        self.group_in(group, path, harness, at, "/srv/ahjo");
    }

    fn group_in(&self, group: &str, path: &str, harness: Option<&str>, at: u64, folder: &str) {
        let unit = path.rsplit('/').next().unwrap();
        self.add(
            "groups.jsonl",
            json!({"event": "appeared", "v": 1, "group": group, "at": at, "path": path,
                   "unit": unit, "uid": 1000, "cadence": "minute", "found": "event"}),
        );
        let session = match harness {
            Some(h) => json!({"name": "s", "tmux_id": "$1", "harness": h, "key": null}),
            None => json!({"not_measured": "no session"}),
        };
        self.add(
            "attribution.jsonl",
            json!({"v": 1, "group": group, "at": at, "pid": 1, "program": "x",
                   "user": {"uid": 1000, "name": null}, "project_folder": folder,
                   "session": session, "heavy": null, "gpu": null}),
        );
    }

    fn ended(&self, group: &str, at: u64) {
        self.add(
            "groups.jsonl",
            json!({"event": "ended", "v": 1, "group": group, "at": at, "noticed_at": at,
                   "last_sample_at": at, "ending": {"not_measured": "x"}}),
        );
    }

    fn sample(&self, group: &str, t: u64, cpu_usec: u64, memory: u64) {
        let day = hours::day(t);
        self.add(
            &format!("series/{day}.jsonl"),
            json!({"v": 1, "group": group, "t": t, "current": memory, "memory_peak": memory,
                   "anon": memory, "shmem": 0, "kernel": 0, "file": 0, "file_mapped": 0,
                   "swap": 0, "swap_peak": 0, "ceiling": null, "ceiling_hits": 0, "oom_kills": 0,
                   "refaults_file": 0, "major_faults": 0, "mem_pressure_some_us": 0,
                   "mem_pressure_full_us": 0, "io_pressure_some_us": 0, "cpu_usec": cpu_usec,
                   "pids": 1}),
        );
    }

    /// The machine at `t`: `busy` of `total` CPU microseconds so far,
    /// `used` of 32 GiB, and the user slice's OOM kills so far.
    fn machine(&self, t: u64, busy: u64, total: u64, used: u64, oom: u64) {
        let day = hours::day(t);
        self.add(
            &format!("machine/{day}.jsonl"),
            json!({"v": 1, "t": t,
                   "wsl": {"total": 32 * GIB, "available": 32 * GIB - used, "swap_total": 0, "swap_free": 0},
                   "cpu": {"busy_usec": busy, "total_usec": total},
                   "pressure": {"memory_some_us": 0, "memory_full_us": 0, "io_some_us": 0, "io_full_us": 0, "cpu_some_us": 0},
                   "windows": {"total": 64 * GIB, "available": 40 * GIB, "committed": 0, "commit_limit": 0, "vm_working_set": 0},
                   "gpu": [{"name": "card", "used": 0, "total": 16, "util": 10.0}],
                   "slices": {"user.slice": {"current": 0, "anon": 0, "file": 0, "swap": 0, "ceiling": null,
                       "oom_kills": oom, "mem_pressure_some_us": 0, "mem_pressure_full_us": 0, "cpu_usec": 0}},
                   "disks": []}),
        );
    }

    /// The machine at `t` as a node that reads the file cache writes it:
    /// `used` of 32 GiB, `free` holding nothing, `file_cache` cached.
    fn machine_cached(&self, t: u64, used: u64, free: u64, file_cache: u64) {
        let day = hours::day(t);
        self.add(
            &format!("machine/{day}.jsonl"),
            json!({"v": 1, "t": t,
                   "wsl": {"total": 32 * GIB, "available": 32 * GIB - used, "swap_total": 0,
                           "swap_free": 0, "free": free, "file_cache": file_cache},
                   "cpu": {"busy_usec": 0, "total_usec": 0},
                   "pressure": {"not_measured": "x"}, "windows": {"not_measured": "x"},
                   "gpu": {"not_measured": "x"}, "slices": {}, "disks": []}),
        );
    }

    /// A list of private workspaces naming `roots`, kept beside the records.
    fn private(&self, roots: &[&Path]) -> hours::PrivateList {
        let list = self.dir.join("private-workspaces.json");
        let roots: Vec<Value> = roots.iter().map(|r| json!({"path": r})).collect();
        std::fs::write(&list, json!({ "roots": roots }).to_string()).unwrap();
        hours::PrivateList {
            list: Some(list),
            home: None,
        }
    }

    /// A list that is not there.
    fn no_private(&self) -> hours::PrivateList {
        hours::PrivateList {
            list: Some(self.dir.join("no-such-list.json")),
            home: None,
        }
    }

    fn load(&self, journalctl: Option<PathBuf>) -> Arc<Load> {
        Arc::new(Load {
            records: Some(self.dir.clone()),
            journalctl,
            hour: None,
            held: None,
            private: self.private(&[]),
        })
    }
}

impl Drop for Records {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A journal whose boots are the machine starting at `at`, Unix ms, each
/// with its last line half an hour later.
fn journal(dir: &Path, at: &[u64]) -> PathBuf {
    let boots: Vec<Value> = at
        .iter()
        .map(|t| json!({"index": 0, "boot_id": "b", "first_entry": t * 1000, "last_entry": (t + HOUR / 2) * 1000}))
        .collect();
    let path = dir.join("journalctl");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\necho '{}'\n",
            serde_json::to_string(&boots).unwrap()
        ),
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

fn memory_of(hour: &HourLoad, group: LoadGroup) -> u64 {
    hour.uses
        .iter()
        .filter(|u| u.group == group)
        .map(|u| u.memory)
        .sum()
}

fn processor_of(hour: &HourLoad, group: LoadGroup) -> f32 {
    hour.uses
        .iter()
        .filter(|u| u.group == group)
        .map(|u| u.processor)
        .sum()
}

/// An agent's harness holds 2 GiB all hour; a heavy job holds 8 GiB for
/// the hour's first five minutes and ends. Each minute's groups are summed
/// and the hour is their average, so the job counts for its five minutes;
/// an hour where the groups hold more than the machine said it used is
/// held to the machine's reading.
#[test]
fn an_hours_memory_is_each_minutes_sum_averaged() {
    let r = Records::new("load-minutes");
    let manager = "user.slice/user-1000.slice/user@1000.service";
    r.group(
        "agent",
        &format!("{manager}/agents.slice/run-r1.scope"),
        Some("claude-code"),
        HOUR0 - MINUTE,
    );
    r.group(
        "job",
        &format!("{manager}/heavyjobs.slice/heavy-1.scope"),
        None,
        HOUR0 - MINUTE,
    );
    r.group(
        "desk",
        &format!("{manager}/app.slice/app-desk.slice/desk@ahjo.service"),
        None,
        HOUR0 - MINUTE,
    );
    r.ended("job", HOUR0 + 4 * MINUTE + 1000);
    for m in 0..60u64 {
        let t = HOUR0 + m * MINUTE;
        r.sample("agent", t, m * 60_000_000, 2 * GIB);
        r.sample("desk", t, 0, GIB / 2);
        if m < 5 {
            r.sample("job", t, m * 120_000_000, 8 * GIB);
        }
        // 24 threads: 1440 s of CPU a minute, a quarter busy; 12 GiB used.
        r.machine(t + 500, m * 360_000_000, m * 1_440_000_000, 12 * GIB, 0);
    }
    // The next hour: the groups say more than the machine uses.
    for m in 0..60u64 {
        let t = HOUR0 + HOUR + m * MINUTE;
        r.sample("agent", t, 0, 20 * GIB);
        r.sample("desk", t, 0, 20 * GIB);
        r.machine(t + 500, 0, 0, 10 * GIB, 0);
    }
    let (hours, _) =
        hours::work_out(&r.dir, &r.private(&[]), HOUR0, HOUR0 + 2 * HOUR, false).unwrap();
    let first = &hours[0];
    assert_eq!(first.minutes, 60);
    assert_eq!(memory_of(first, LoadGroup::AgentHarnesses), 2 * GIB);
    // Five of sixty minutes at 8 GiB, never 8 GiB over the hour.
    let job = memory_of(first, LoadGroup::HeavyJobs);
    assert!(job.abs_diff(8 * GIB * 5 / 60) < GIB / 100, "{job}");
    assert_eq!(memory_of(first, LoadGroup::Desks), GIB / 2);
    let all: u64 = first.uses.iter().map(|u| u.memory).sum();
    assert_eq!(
        all,
        12 * GIB,
        "the system holds the rest of what the machine used"
    );
    let names: Vec<&str> = first
        .uses
        .iter()
        .filter(|u| u.group == LoadGroup::AgentHarnesses)
        .map(|u| u.name.as_str())
        .collect();
    assert_eq!(names, ["Claude Code"]);
    assert!((first.processor.unwrap() - 25.).abs() < 0.01);
    // The agent's minute: 60 of 1440 CPU seconds.
    assert!((processor_of(first, LoadGroup::AgentHarnesses) - 100. / 24.).abs() < 0.01);
    let second = &hours[1];
    let groups: u64 = second
        .uses
        .iter()
        .filter(|u| u.group != LoadGroup::System)
        .map(|u| u.memory)
        .sum();
    assert!(groups <= 10 * GIB, "{groups} is more than the machine used");
    assert!(groups > 10 * GIB - GIB / 100);
}

/// The load is read from the hours' summaries: with the series gone, the
/// hours read the same, out-of-memory kills in the hour they happened,
/// restarts from the journal, an hour nothing recorded left out.
#[tokio::test]
async fn the_load_is_read_from_the_hours_never_the_series() {
    let r = Records::new("load-show");
    let manager = "user.slice/user-1000.slice/user@1000.service";
    r.group(
        "agent",
        &format!("{manager}/agents.slice/run-r1.scope"),
        Some("openai-codex"),
        HOUR0,
    );
    for m in 0..60u64 {
        let t = HOUR0 + m * MINUTE;
        r.sample("agent", t, m * 1_000_000, GIB);
        // Two kills at 06:51, one at 06:52.
        let oom = match m {
            0..51 => 3,
            51 => 5,
            _ => 6,
        };
        r.machine(t, m * 100, m * 1000, 4 * GIB, oom);
    }
    // 07:00 is off; 08:00 is recorded again.
    for m in 0..60u64 {
        r.machine(HOUR0 + 2 * HOUR + m * MINUTE, m * 100, m * 1000, 4 * GIB, 0);
    }
    let worked = hours::missing(&r.dir, &r.private(&[]), HOUR0 + 3 * HOUR).unwrap();
    let mut text = String::new();
    for hour in &worked {
        text += &serde_json::to_string(hour).unwrap();
        text.push('\n');
    }
    std::fs::write(r.dir.join("hours.jsonl"), text).unwrap();
    std::fs::remove_dir_all(r.dir.join("series")).unwrap();
    std::fs::remove_dir_all(r.dir.join("machine")).unwrap();

    let restart = HOUR0 + 2 * HOUR + 20 * MINUTE;
    let shown = r
        .load(Some(journal(&r.dir, &[HOUR0 - 40 * 24 * HOUR, restart])))
        .show(
            LoadShow {
                days: Some(1),
                hour: None,
            },
            "n".into(),
            HOUR0 + 3 * HOUR + 1,
        )
        .await
        .unwrap();
    let starts: Vec<u64> = shown.hours.iter().map(|h| h.hour).collect();
    assert_eq!(
        starts,
        [HOUR0, HOUR0 + 2 * HOUR],
        "the hour with nothing recorded is left out"
    );
    assert_eq!(shown.hours[0].oom_kills, 3);
    assert_eq!(
        shown.hours[1].oom_kills, 0,
        "nothing is differenced across the hour the node was off"
    );
    assert_eq!(shown.restarts, [restart]);
    assert_eq!(
        shown.up,
        [
            [HOUR0 - 40 * 24 * HOUR, HOUR0 - 40 * 24 * HOUR + HOUR / 2],
            [restart, HOUR0 + 3 * HOUR + 1]
        ],
        "the boots in the span and the last before it, first line to last; \
         the one running up until now"
    );
    assert_eq!(shown.recorded_from, Some(HOUR0));
    assert_eq!(shown.from, HOUR0 + 4 * HOUR - 24 * HOUR);
    assert!(shown.threads > 0);
    assert!(processor_of(&shown.hours[0], LoadGroup::AgentHarnesses) > 0.);
    assert!(shown.hours[0].uses.iter().any(|u| u.name == "Codex"));
    assert!(shown.minutes.is_none());

    // Without a journal the restarts say why, and the hours still come.
    let shown = r
        .load(None)
        .show(
            LoadShow {
                days: Some(1),
                hour: None,
            },
            "n".into(),
            HOUR0 + 3 * HOUR + 1,
        )
        .await
        .unwrap();
    assert_eq!(shown.hours.len(), 2);
    assert!(shown.restarts_unread.is_some());
}

/// A boot that began before the span and runs still is up across all of
/// it, though the journal's last line is older than now.
#[tokio::test]
async fn a_boot_from_before_the_span_is_up_until_now() {
    let r = Records::new("load-straddle");
    let booted = HOUR0 - 30 * HOUR;
    let now = HOUR0 + 3 * HOUR + 1;
    let shown = r
        .load(Some(journal(&r.dir, &[HOUR0 - 40 * 24 * HOUR, booted])))
        .show(
            LoadShow {
                days: Some(1),
                hour: None,
            },
            "n".into(),
            now,
        )
        .await
        .unwrap();
    assert!(booted < shown.from, "the boot straddles the span's start");
    assert!(shown.restarts.is_empty(), "no restart inside the span");
    let before = HOUR0 - 40 * 24 * HOUR;
    assert_eq!(
        shown.up,
        [[before, before + HOUR / 2], [booted, now]],
        "the boot before, then this one up from its start until now"
    );
}

/// An hour opened is read minute by minute, each group's part in each.
#[tokio::test]
async fn an_hour_opens_minute_by_minute() {
    let r = Records::new("load-hour");
    let manager = "user.slice/user-1000.slice/user@1000.service";
    r.group(
        "agent",
        &format!("{manager}/agents.slice/run-r1.scope"),
        Some("claude-code"),
        HOUR0,
    );
    for m in 0..60u64 {
        let t = HOUR0 + m * MINUTE;
        r.sample("agent", t, m * 72_000_000, 3 * GIB);
        r.machine(t + 500, m * 144_000_000, m * 1_440_000_000, 5 * GIB, 0);
    }
    let shown = r
        .load(None)
        .show(
            LoadShow {
                days: None,
                hour: Some(HOUR0),
            },
            "n".into(),
            HOUR0 + 2 * HOUR,
        )
        .await
        .unwrap();
    let minutes = shown.minutes.unwrap();
    assert_eq!(minutes.len(), 60);
    let agents = 0;
    let later = &minutes[10];
    assert!((later.processor.unwrap() - 10.).abs() < 0.01);
    assert!((later.processor_by[agents] - 5.).abs() < 0.01);
    assert_eq!(later.memory_by[agents], 3 * GIB);
    assert_eq!(later.memory_by.iter().sum::<u64>(), 5 * GIB);
    assert_eq!(
        shown.hours.len(),
        1,
        "the hour opened, worked out though not yet summed"
    );

    let refused = r
        .load(None)
        .show(
            LoadShow {
                days: None,
                hour: Some(HOUR0 + 1),
            },
            "n".into(),
            HOUR0 + 2 * HOUR,
        )
        .await
        .unwrap_err();
    assert_eq!(refused.code, ahjo_host_contract::BAD_REQUEST);
}

fn heavy_names(hour: &HourLoad) -> Vec<&str> {
    let mut names: Vec<&str> = hour
        .uses
        .iter()
        .filter(|u| u.group == LoadGroup::HeavyJobs)
        .map(|u| u.name.as_str())
        .collect();
    names.sort_unstable();
    names
}

/// Three heavy jobs, two of them Host's: one in a folder below a private root, one in a folder
/// whose name only begins like the root's, one in an ordinary project.
fn heavy_jobs(r: &Records, root: &Path) {
    let manager = "user.slice/user-1000.slice/user@1000.service";
    let beside = r.dir.join("tavernish/public-tool");
    for (group, scope, folder) in [
        (
            "hidden",
            "hostjobs.slice/host-hidden.scope",
            root.join("secret-subproject"),
        ),
        ("beside", "heavyjobs.slice/heavy-beside.scope", beside),
        (
            "open",
            "hostjobs.slice/host-open.scope",
            PathBuf::from("/srv/ahjo"),
        ),
    ] {
        r.group_in(
            group,
            &format!("{manager}/{scope}"),
            None,
            HOUR0 - MINUTE,
            folder.to_str().unwrap(),
        );
    }
    for m in 0..60u64 {
        let t = HOUR0 + m * MINUTE;
        for group in ["hidden", "beside", "open"] {
            r.sample(group, t, m * 60_000_000, GIB);
        }
        r.machine(t + 500, m * 360_000_000, m * 1_440_000_000, 12 * GIB, 0);
    }
}

/// A heavy job under a private workspace is told as one, and never by its
/// folder; a folder is under a root by whole components, so `tavernish`
/// is not under `tavern`. Nothing under the root is looked at: it cannot
/// be read here.
#[test]
fn a_heavy_job_under_a_private_workspace_is_not_named() {
    use std::os::unix::fs::PermissionsExt;
    let r = Records::new("load-private");
    let root = r.dir.join("tavern");
    std::fs::create_dir_all(root.join("secret-subproject")).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).unwrap();
    heavy_jobs(&r, &root);
    let (hours, _) =
        hours::work_out(&r.dir, &r.private(&[&root]), HOUR0, HOUR0 + HOUR, false).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(
        heavy_names(&hours[0]),
        ["ahjo", "private workspace", "public-tool"]
    );
    let text = serde_json::to_string(&hours[0]).unwrap();
    assert!(!text.contains("secret-subproject"), "{text}");
}

/// A private root that is a link counts at its real path too: a job's
/// folder is read from its working folder, which is always the real path.
#[test]
fn a_private_root_that_is_a_link_holds_the_real_folder() {
    let r = Records::new("load-private-link");
    let real = r.dir.join("real-tavern");
    std::fs::create_dir_all(real.join("secret-subproject")).unwrap();
    let link = r.dir.join("tavern");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    heavy_jobs(&r, &real);
    let (hours, _) =
        hours::work_out(&r.dir, &r.private(&[&link]), HOUR0, HOUR0 + HOUR, false).unwrap();
    assert_eq!(
        heavy_names(&hours[0]),
        ["ahjo", "private workspace", "public-tool"]
    );
}

/// Without the private list no heavy job is named by its folder, and
/// `load_show` says why once.
#[tokio::test]
async fn without_the_private_list_no_heavy_job_is_named() {
    let r = Records::new("load-private-unread");
    let root = r.dir.join("tavern");
    heavy_jobs(&r, &root);
    let (hours, _) = hours::work_out(&r.dir, &r.no_private(), HOUR0, HOUR0 + HOUR, false).unwrap();
    assert_eq!(heavy_names(&hours[0]), ["heavy job"]);

    let load = Arc::new(Load {
        records: Some(r.dir.clone()),
        journalctl: None,
        hour: None,
        held: None,
        private: r.no_private(),
    });
    let shown = load
        .show(
            LoadShow {
                days: Some(1),
                hour: None,
            },
            "n".into(),
            HOUR0 + 2 * HOUR,
        )
        .await
        .unwrap();
    let why = shown.heavy_unnamed.expect("why no job is named");
    assert!(why.contains("private list"), "{why}");
    let read = r.load(None).show(
        LoadShow {
            days: Some(1),
            hour: None,
        },
        "n".into(),
        HOUR0 + 2 * HOUR,
    );
    assert!(read.await.unwrap().heavy_unnamed.is_none());
}

/// `hours.jsonl` is read back from its end in pieces; a piece that starts
/// within a character of a name still reads, from the next line on.
#[tokio::test]
async fn hours_read_back_from_within_a_character() {
    let r = Records::new("load-utf8");
    let manager = "user.slice/user-1000.slice/user@1000.service";
    r.group(
        "agent",
        &format!("{manager}/agents.slice/run-r1.scope"),
        Some("claude-code"),
        HOUR0 - MINUTE,
    );
    for m in 0..60u64 {
        let t = HOUR0 + m * MINUTE;
        r.sample("agent", t, m * 60_000_000, GIB);
        r.machine(t + 500, m * 360_000_000, m * 1_440_000_000, 4 * GIB, 0);
    }
    let (worked, _) = hours::work_out(&r.dir, &r.private(&[]), HOUR0, HOUR0 + HOUR, false).unwrap();
    let template = worked[0].clone();
    let line = |hour: u64, pad: usize| {
        let mut h = template.clone();
        h.hour = hour;
        for u in &mut h.uses {
            u.name = format!("{}{}", "ä".repeat(300), "x".repeat(pad));
        }
        serde_json::to_string(&h).unwrap() + "\n"
    };
    let count = 400u64;
    let first = HOUR0 - (count - 1) * HOUR;
    let text = (0..4)
        .map(|pad| {
            let mut text: String = (0..count - 1).map(|i| line(first + i * HOUR, 0)).collect();
            text += &line(HOUR0, pad);
            text
        })
        .find(|text| {
            // Where the first piece read back starts: within a character.
            let at = text.len() - 256 * 1024;
            (0x80..0xC0).contains(&text.as_bytes()[at])
        })
        .expect("a padding that cuts a character");
    std::fs::write(r.dir.join("hours.jsonl"), text).unwrap();

    let shown = r
        .load(None)
        .show(
            LoadShow {
                days: Some(1),
                hour: None,
            },
            "n".into(),
            HOUR0 + HOUR,
        )
        .await
        .expect("the hours read");
    assert_eq!(shown.hours.len(), 23, "from 22 hours before HOUR0 on");
    assert_eq!(shown.hours.last().unwrap().hour, HOUR0);
    assert_eq!(shown.recorded_from, Some(first));
}

fn gzip(path: &Path) {
    use std::io::Write;
    let text = std::fs::read(path).unwrap();
    let packed = std::fs::File::create(path.with_extension("jsonl.gz")).unwrap();
    let mut encoder = flate2::write::GzEncoder::new(packed, flate2::Compression::default());
    encoder.write_all(&text).unwrap();
    encoder.finish().unwrap();
    std::fs::remove_file(path).unwrap();
}

/// The hour after UTC midnight is differenced from the last minutes of the
/// day before, read from that day's packed file.
#[test]
fn the_first_hour_of_a_day_reads_the_packed_day_before() {
    let r = Records::new("load-midnight");
    let manager = "user.slice/user-1000.slice/user@1000.service";
    let midnight = HOUR0 + 18 * HOUR;
    r.group(
        "agent",
        &format!("{manager}/agents.slice/run-r1.scope"),
        Some("claude-code"),
        midnight - HOUR,
    );
    for m in 0..70u64 {
        let t = midnight - 10 * MINUTE + m * MINUTE;
        // A whole thread busy throughout: 60 of 1440 CPU seconds a minute.
        r.sample("agent", t, m * 60_000_000, GIB);
        r.machine(t + 500, m * 60_000_000, m * 1_440_000_000, 4 * GIB, 0);
    }
    let before = hours::day(midnight - 1);
    assert_ne!(before, hours::day(midnight));
    gzip(&r.dir.join("series").join(format!("{before}.jsonl")));
    gzip(&r.dir.join("machine").join(format!("{before}.jsonl")));
    let (worked, _) =
        hours::work_out(&r.dir, &r.private(&[]), midnight, midnight + HOUR, false).unwrap();
    let hour = &worked[0];
    assert_eq!(hour.hour, midnight);
    assert_eq!(hour.minutes, 60);
    // The 00:00 minute is differenced from 23:59's sample, so every one of
    // the hour's sixty minutes counts.
    let agent = processor_of(hour, LoadGroup::AgentHarnesses);
    assert!((agent - 100. / 24.).abs() < 0.01, "{agent}");
    assert!((hour.processor.unwrap() - 100. / 24.).abs() < 0.01);
}

/// The file cache is the hour's average of what the machine gives back,
/// held within the room it has (available less free), and kept out of
/// the memory used; an hour of lines from before it was read has none.
#[test]
fn the_file_cache_is_given_back_room_apart_from_what_is_used() {
    let r = Records::new("load-file-cache");
    for m in 0..60u64 {
        let t = HOUR0 + m * MINUTE;
        // 12 GiB used, 2 GiB free, so 18 GiB of room: 10 GiB of cache for
        // half the hour, then a cache read larger than the room.
        let cache = if m < 30 { 10 * GIB } else { 25 * GIB };
        r.machine_cached(t + 500, 12 * GIB, 2 * GIB, cache);
    }
    for m in 0..60u64 {
        r.machine(HOUR0 + HOUR + m * MINUTE + 500, 0, 0, 12 * GIB, 0);
    }
    let (hours, _) =
        hours::work_out(&r.dir, &r.private(&[]), HOUR0, HOUR0 + 2 * HOUR, false).unwrap();
    assert_eq!(
        hours[0].linux_file_cache,
        Some(14 * GIB),
        "10 and 18 averaged"
    );
    assert_eq!(
        hours[0].linux,
        Some(12 * GIB),
        "the cache is not used memory"
    );
    assert_eq!(hours[0].linux_peak, Some(12 * GIB));
    assert_eq!(hours[1].linux_file_cache, None, "not read then, not zero");
    let line = serde_json::to_string(&hours[1]).unwrap();
    assert!(!line.contains("linux_file_cache"), "{line}");
}

/// The hour a node is upgraded, its first lines without the cache and the
/// rest with it, has no cache figure: half an hour's average over the
/// whole hour's used memory could pass the total.
#[test]
fn an_hour_partly_with_the_cache_has_none() {
    let r = Records::new("load-file-cache-upgrade");
    for m in 0..60u64 {
        let t = HOUR0 + m * MINUTE + 500;
        if m < 20 {
            r.machine(t, 0, 0, 30 * GIB, 0);
        } else {
            r.machine_cached(t, 2 * GIB, GIB, 29 * GIB);
        }
    }
    let (hours, _) = hours::work_out(&r.dir, &r.private(&[]), HOUR0, HOUR0 + HOUR, false).unwrap();
    assert!(hours[0].linux.is_some());
    assert_eq!(hours[0].linux_file_cache, None);
}
