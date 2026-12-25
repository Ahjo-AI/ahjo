//! Host's meter: measures every group under the user slices and writes
//! what it read to the records folder (`[host] records`), defined in
//! `ahjo_host_contract::record`. It changes nothing on the machine: it
//! admits, stops and slows no work.
//!
//! - **Groups** are found by the kernel's inotify events on each slice
//!   (`tree.rs`), so finding them costs nothing while nothing changes.
//! - **Samples.** A job (a group in one of [`JOB_SLICES`]) is read
//!   every [`JOB_EVERY`] while one runs, and not at all while none does;
//!   what it holds is read every [`HELD_EVERY`] too, for its peak.
//!   Every other group, each slice and the machine are read once a minute,
//!   with the node's own minute reading (`Meter::minute`), and each group
//!   once more a second after it appears, with its attribution.
//! - **Endings.** A group's cgroup is gone when it ends, so nothing is
//!   read from it then: its counters stop at its last sample (a job's
//!   peak at its last read), and how it
//!   ended (a clean exit, a kill and by which guard, its final CPU time) is
//!   read from the journal a few seconds later (`journal.rs`).
//! - **Gaps.** While the node is down nothing is measured. Each start
//!   writes a `started` line naming the gap and the groups alive across it;
//!   groups that ended in the gap are written as ended then, with what the
//!   journal says of them.
//!
//! - **Hours.** Each line written is also summed into the hour it falls
//!   in (`hours.rs`); as an hour ends, its summary is added to
//!   `hours.jsonl`. An hour the meter did not see whole (it started during
//!   it) is worked out from the day files instead, and a start works out
//!   once every earlier hour the file lacks. The hour so far is kept for
//!   the load command ([`Meter::hour`]), so reading the load never reads
//!   the series.
//!
//! One loop owns the records and writes every line; what takes time
//! (attribution, the journal, Windows) runs beside it, a few at a time,
//! and sends its lines back. A group is known by its cgroup's inode, not
//! its path: what is read at a path counts only while the inode is the
//! group's.

mod attribution;
pub(crate) mod cgroup;
pub mod hours;
mod journal;
pub(crate) mod machine;
mod order;
pub(crate) mod store;
mod tree;

use std::collections::HashMap;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ahjo_host_contract::record::{
    FoundBy, GroupAppeared, GroupAttribution, GroupEnded, GroupEnding, GroupEvent, GroupSample,
    HourLoad, MachineSample, Measured, MeterStarted, OpenGroup, RECORD_VERSION, SampleCadence,
};
use ahjo_host_contract::{Reading, Usage};
use ahjo_node_kit::events::Log;
use tokio::sync::{Semaphore, mpsc};
use tokio::task::JoinHandle;

use crate::host::WindowsNow;

pub use attribution::Sources;
use store::Store;
use tree::{Change, Tree};

/// How often a running job is read.
pub const JOB_EVERY: Duration = Duration::from_secs(2);

/// How often a running job's held memory is read, for its peak. Worked out
/// from 68 real jobs over 10 s and 100 MiB, each read every 0.1 s: reads
/// 2 s apart miss over half of the peaks by more than 256 MiB or 5 %, and
/// reads 0.2 s apart none by that much (ahjo-xzfe, 2026-12-23).
pub const HELD_EVERY: Duration = Duration::from_millis(200);

/// The slice heavy starts its jobs in.
pub const HEAVY_SLICE: &str = "heavyjobs.slice";

/// The slice Host starts its jobs in, each as `host-<claim>.scope`.
pub const HOST_SLICE: &str = "hostjobs.slice";

/// The unit the job of `claim` of Host's runs in.
pub(crate) fn host_unit(claim: &str) -> String {
    format!("host-{claim}.scope")
}

/// The slices whose groups are jobs, whichever tool gave them room: nothing
/// that reads the records tells one tool's from the other's by its slice.
pub const JOB_SLICES: [&str; 2] = [HEAVY_SLICE, HOST_SLICE];

/// Whether the group at `path`, below the cgroup root, is a job.
pub(crate) fn is_job(path: &str) -> bool {
    path.split('/').any(|part| JOB_SLICES.contains(&part))
}

/// What the meter reads and where it writes; [`Settings::of_this_machine`]
/// is the real machine, a test points each at a fake.
#[derive(Clone, Debug)]
pub struct Settings {
    /// The records folder.
    pub records: PathBuf,
    /// The node's id and build, for the `started` line.
    pub node: String,
    pub build: String,
    /// The cgroup root, the folders below it whose groups are measured,
    /// and slices outside those whose totals the machine's line keeps.
    pub root: PathBuf,
    pub tops: Vec<PathBuf>,
    pub other_slices: Vec<PathBuf>,
    pub proc: PathBuf,
    /// This node's user: only its journal is readable.
    pub uid: u32,
    pub journalctl: Option<PathBuf>,
    /// The list of private workspaces: a heavy job under one is never
    /// named by its folder.
    pub private: hours::PrivateList,
    pub powershell: Option<PathBuf>,
    pub sources: Sources,
    pub job_every: Duration,
    /// How often a job's held memory is read, for its peak.
    pub held_every: Duration,
    /// The least time between two machine lines.
    pub minute: Duration,
    pub attribute_after: Duration,
    pub ending_after: Duration,
}

const POWERSHELL: &str = "/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe";

impl Settings {
    pub fn of_this_machine(records: PathBuf, node: String) -> Settings {
        let found = |path: &str| Some(PathBuf::from(path)).filter(|p| p.is_file());
        Settings {
            records,
            node,
            build: ahjo_node_kit::VERSION.to_owned(),
            root: "/sys/fs/cgroup".into(),
            tops: vec!["user.slice".into()],
            other_slices: vec!["system.slice".into()],
            proc: "/proc".into(),
            uid: unsafe { libc::getuid() },
            journalctl: journalctl(),
            private: hours::PrivateList::default(),
            powershell: found(POWERSHELL),
            sources: Sources::of_this_machine(),
            job_every: JOB_EVERY,
            held_every: HELD_EVERY,
            minute: Duration::from_secs(55),
            attribute_after: Duration::from_secs(1),
            ending_after: Duration::from_secs(3),
        }
    }
}

/// This machine's `journalctl`, where it has one.
pub fn journalctl() -> Option<PathBuf> {
    let found = |path: &str| Some(PathBuf::from(path)).filter(|p| p.is_file());
    found("/usr/bin/journalctl").or_else(|| found("/bin/journalctl"))
}

/// The meter while it runs; dropping it stops it.
pub struct Meter {
    readings: mpsc::Sender<Reading>,
    hour: Hour,
    held: Held,
    windows: WindowsNow,
    task: JoinHandle<()>,
}

/// The hour so far, as the meter has summed it.
pub type Hour = Arc<Mutex<Option<HourLoad>>>;

/// Whether the meter is working hours out from the day files, and why
/// ended hours are held back from `hours.jsonl`, while they are.
pub type Held = Arc<Mutex<Holding>>;

#[derive(Clone, Debug, Default)]
pub struct Holding {
    /// Hours are being worked out: what a start fills in, or a gap.
    pub working: bool,
    /// Why ended hours wait: an earlier one could not be worked out.
    pub why: Option<String>,
}

impl Meter {
    /// Starts measuring into `settings.records`. A failure it cannot get
    /// past stops it, with a failure in the node's events.
    pub fn start(settings: Settings, events: Arc<Log>) -> Meter {
        let (readings, received) = mpsc::channel(4);
        let hour = Hour::default();
        let held = Arc::new(Mutex::new(Holding {
            working: true,
            why: None,
        }));
        let windows = WindowsNow::default();
        let shared = (hour.clone(), held.clone(), windows.clone());
        let task = tokio::spawn(async move {
            if let Err(why) = run(settings, &events, received, shared).await {
                events.record("host", true, format!("Host's meter stopped: {why}"));
            }
        });
        Meter {
            readings,
            hour,
            held,
            windows,
            task,
        }
    }

    /// Whether hours are being worked out, and why any are held back.
    pub fn held(&self) -> Held {
        self.held.clone()
    }

    /// The hour so far, kept as each machine line is written.
    pub fn hour(&self) -> Hour {
        self.hour.clone()
    }

    /// Windows' memory, kept as each machine line is written.
    pub fn windows(&self) -> WindowsNow {
        self.windows.clone()
    }

    /// Where the node sends each of its readings: the meter's minute,
    /// with the graphics card and the disks as the node read them.
    pub fn readings(&self) -> mpsc::Sender<Reading> {
        self.readings.clone()
    }
}

impl Drop for Meter {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as u64)
}

/// A group being measured.
struct Live {
    group: String,
    /// Its cgroup's inode: a group read at its path is this one only while
    /// the inode is the same.
    inode: u64,
    unit: String,
    uid: Option<u32>,
    cadence: SampleCadence,
    /// Since when the meter knows it alive: the journal is read from here
    /// for its end.
    since: u64,
    last_sample_at: Option<u64>,
    /// The most memory a job held, over every read of it.
    held_peak: Option<u64>,
}

impl Live {
    /// Reads what the job at `dir` holds now, for its peak. One that cannot
    /// be read, or is another job by now, changes nothing.
    fn hold(&mut self, dir: &Path) {
        let held = cgroup::held(dir);
        if held > self.held_peak && inode_at(dir) == Some(self.inode) {
            self.held_peak = held;
        }
    }
}

/// A group gone, waiting for the journal.
struct Gone {
    at: Option<u64>,
    noticed_at: u64,
    last_sample_at: Option<u64>,
    held_peak: Option<u64>,
}

/// What a task beside the loop has for it to write.
enum Done {
    Attributed(Box<(GroupAttribution, Option<GroupSample>)>),
    Ended(String, Measured<GroupEnding>),
    Machine(Box<MachineSample>),
    Compressed(Result<usize, String>),
    /// Hours worked out from the day files, as [`order::Order`] asked.
    Hours(Result<Vec<HourLoad>, String>),
}

enum Wake {
    Changes(Vec<Change>),
    Jobs,
    Held,
    Minute(Reading),
    Done(Done),
}

/// How many reads (attribution, the journal) run beside the loop at once;
/// the rest wait their turn, so many groups ending together start no more
/// processes than this.
const READS_AT_ONCE: usize = 4;

/// How long before the meter's last line a group that ended while the node
/// was down is looked for in the journal: its own last sample may have
/// been that much earlier.
const GAP_MARGIN_MS: u64 = 10_000;

/// How long after its cgroup went the journal may still log a group's end.
const ENDING_LATE_MS: u64 = 2_000;

async fn run(
    settings: Settings,
    events: &Arc<Log>,
    mut readings: mpsc::Receiver<Reading>,
    (hour, held, windows): (Hour, Held, WindowsNow),
) -> Result<(), String> {
    let store = open(&settings.records, events).await?;
    // The meter sums from the hour it starts in: groups gone before are not
    // needed.
    let sorting = hours::Sorting::read(
        &settings.records,
        &settings.private,
        hours::hour_of(now_ms()),
    )
    .unwrap_or_else(|error| {
        events.record(
            "host",
            true,
            format!("Host's meter could not read who its groups belong to: {error}"),
        );
        hours::Sorting::default().private(&settings.private)
    });
    let boot_id = std::fs::read_to_string(settings.proc.join("sys/kernel/random/boot_id"))
        .map(|id| id.trim().to_owned())
        .map_err(|error| format!("the boot id: {error}"))?;
    let mut tree = Tree::open(&settings.root, &settings.tops)
        .map_err(|error| format!("watching {}: {error}", settings.root.display()))?;
    let (done, mut finished) = mpsc::channel(256);
    let (order, fill) = order::Order::start(now_ms());
    let mut meter = State {
        settings,
        boot_id,
        store,
        events: events.clone(),
        live: HashMap::new(),
        gone: HashMap::new(),
        done,
        reads: Arc::new(Semaphore::new(READS_AT_ONCE)),
        machine_pending: false,
        last_minute: None,
        compressed_before: None,
        fold: hours::Fold::new(sorting),
        order,
        hour,
        held,
        windows,
    };
    meter.start(&tree)?;
    meter.ask(fill);
    events.record(
        "host",
        false,
        format!(
            "Host's meter records to {}",
            meter.settings.records.display()
        ),
    );
    let mut jobs = tokio::time::interval(meter.settings.job_every);
    jobs.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut holding = tokio::time::interval(meter.settings.held_every);
    holding.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        let any_job = meter
            .live
            .values()
            .any(|live| live.cadence == SampleCadence::Job);
        let wake = tokio::select! {
            changes = tree.next() => Wake::Changes(changes),
            _ = jobs.tick(), if any_job => Wake::Jobs,
            _ = holding.tick(), if any_job => Wake::Held,
            Some(reading) = readings.recv() => Wake::Minute(reading),
            Some(done) = finished.recv() => Wake::Done(done),
        };
        match wake {
            Wake::Changes(changes) => {
                for change in changes {
                    meter.change(change, &tree)?;
                }
            }
            Wake::Jobs => meter.sample(SampleCadence::Job, &tree)?,
            Wake::Held => meter.hold(),
            Wake::Minute(reading) => meter.minute(&reading, &tree)?,
            Wake::Done(done) => meter.write(done)?,
        }
    }
}

/// The records, once no other process writes them: an upgrade's new node
/// waits here for the old one to go.
async fn open(dir: &Path, events: &Log) -> Result<Store, String> {
    let mut said = false;
    loop {
        match Store::open(dir) {
            Ok(store) => return Ok(store),
            Err(error) if store::is_held(&error) => {
                if !said {
                    events.record(
                        "host",
                        false,
                        "Host's meter waits for another node to stop writing its records",
                    );
                    said = true;
                }
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            Err(error) => return Err(format!("{}: {error}", dir.display())),
        }
    }
}

struct State {
    settings: Settings,
    boot_id: String,
    store: Store,
    events: Arc<Log>,
    /// By path: one group lives at a path at a time.
    live: HashMap<PathBuf, Live>,
    gone: HashMap<String, Gone>,
    done: mpsc::Sender<Done>,
    reads: Arc<Semaphore>,
    /// A machine line is being made beside the loop; the next minute does
    /// not start another.
    machine_pending: bool,
    last_minute: Option<u64>,
    compressed_before: Option<String>,
    /// The lines written, summed by the hour.
    fold: hours::Fold,
    /// The order ended hours are written in.
    order: order::Order,
    hour: Hour,
    held: Held,
    windows: WindowsNow,
}

fn written(error: std::io::Error) -> String {
    format!("writing the records: {error}")
}

/// The inode of the cgroup at `dir` now, if there is one.
fn inode_at(dir: &Path) -> Option<u64> {
    std::fs::metadata(dir).ok().map(|m| m.ino())
}

impl State {
    fn cadence(rel: &Path) -> SampleCadence {
        if is_job(&rel.to_string_lossy()) {
            SampleCadence::Job
        } else {
            SampleCadence::Minute
        }
    }

    /// A group's id: paths are reused, a boot id and an inode are not.
    fn id(&self, inode: u64) -> String {
        format!("{}:{}:{inode}", self.settings.node, self.boot_id)
    }

    fn live(&self, rel: &Path, inode: u64, since: u64) -> Live {
        Live {
            group: self.id(inode),
            inode,
            unit: unit(rel),
            uid: tree::uid(rel),
            cadence: State::cadence(rel),
            since,
            last_sample_at: None,
            held_peak: None,
        }
    }

    /// Takes over from the records as they were: the groups alive across
    /// the gap go on, the ones gone in it are ended, the new ones appear.
    fn start(&mut self, tree: &Tree) -> Result<(), String> {
        let now = now_ms();
        let before = self
            .store
            .before(&store::day(now))
            .map_err(|error| format!("reading the records: {error}"))?;
        let mut continuing = Vec::new();
        let mut new = Vec::new();
        for rel in tree.groups() {
            let Some(inode) = tree.inode(&rel) else {
                continue;
            };
            // The same group: its inode, and its path, as cgroup v2 never
            // renames one (a filesystem that gives a freed inode to the
            // next folder would otherwise pass a new group for an old).
            let same = before
                .open
                .get(&self.id(inode))
                .is_some_and(|open| Path::new(&open.path) == rel);
            if same {
                continuing.push((rel, inode));
            } else {
                new.push((rel, inode));
            }
        }
        let alive: Vec<String> = continuing.iter().map(|(_, i)| self.id(*i)).collect();
        let ended: Vec<OpenGroup> = before
            .open
            .values()
            .filter(|open| !alive.contains(&open.group))
            .cloned()
            .collect();
        self.store
            .group(&GroupEvent::Started(MeterStarted {
                v: RECORD_VERSION,
                at: now,
                node: self.settings.node.clone(),
                build: self.settings.build.clone(),
                boot_id: self.boot_id.clone(),
                gap_from: before.last_at,
                continuing: continuing
                    .iter()
                    .map(|(rel, inode)| OpenGroup {
                        group: self.id(*inode),
                        path: rel.to_string_lossy().into_owned(),
                    })
                    .collect(),
            }))
            .map_err(written)?;
        for (rel, inode) in continuing {
            let live = self.live(&rel, inode, now);
            self.live.insert(rel, live);
        }
        for (rel, inode) in new {
            self.appear(rel, inode, FoundBy::Start, now)?;
        }
        // Its end was after its last line, which was at or before the
        // meter's last; a few seconds' margin finds lines logged then.
        let from = before
            .last_at
            .map_or(0, |last| last.saturating_sub(GAP_MARGIN_MS));
        for open in ended {
            let rel = PathBuf::from(&open.path);
            self.gone.insert(
                open.group.clone(),
                Gone {
                    at: None,
                    noticed_at: now,
                    last_sample_at: None,
                    held_peak: None,
                },
            );
            self.ask_journal(open.group, &rel, tree::uid(&rel), from, now);
        }
        self.compress(now);
        Ok(())
    }

    /// Works out what the order asks for beside the loop.
    fn ask(&mut self, ask: order::Ask) {
        let (dir, done) = (self.store.dir().to_owned(), self.done.clone());
        let private = self.settings.private.clone();
        tokio::spawn(async move {
            let worked = tokio::task::spawn_blocking(move || match ask {
                order::Ask::After { before } => hours::missing(&dir, &private, before),
                order::Ask::Hour(hour) => {
                    hours::work_out(&dir, &private, hour, hour + hours::HOUR_MS, false)
                        .map(|(hours, _)| hours)
                }
            })
            .await
            .map_err(|error| error.to_string())
            .and_then(|r| r.map_err(|error| error.to_string()));
            let _ = done.send(Done::Hours(worked)).await;
        });
    }

    /// Sums a written line's hour; an hour it ends is kept.
    fn summed(&mut self, ended: Option<HourLoad>) -> Result<(), String> {
        let Some(ended) = ended else {
            return Ok(());
        };
        if let Some(ask) = self.order.ended(ended) {
            self.ask(ask);
        }
        self.keep_hours()
    }

    /// Writes the hours the order has ready, and says why any are held.
    fn keep_hours(&mut self) -> Result<(), String> {
        let ready = self.order.ready(self.store.last_hour());
        let at = |t: u64| {
            jiff::Timestamp::from_millisecond(t as i64).map_or(t.to_string(), |t| t.to_string())
        };
        if let Some((last, next)) = ready.jumped {
            self.events.record(
                "host",
                true,
                format!(
                    "Host's meter has no hours from {} to {}, longer than it fills in: \
                     the clock jumped or the machine was off; the gap stays",
                    at(last + hours::HOUR_MS),
                    at(next)
                ),
            );
        }
        // An hour ending more than an hour from now came from a clock run
        // ahead; written, it would keep out every real hour after it.
        let latest = now_ms() + hours::HOUR_MS;
        for hour in ready.write {
            if hour.hour + hours::HOUR_MS > latest {
                self.events.record(
                    "host",
                    true,
                    format!(
                        "Host's meter kept out the hour from {} for ending after now: \
                         the clock ran ahead",
                        at(hour.hour)
                    ),
                );
                continue;
            }
            if !self.store.hour(&hour).map_err(written)? {
                self.events.record(
                    "host",
                    true,
                    format!(
                        "Host's meter kept out the hour from {} for coming after a later one",
                        hour.hour
                    ),
                );
            }
        }
        // Asked after what is ready is written, so the gap is worked out
        // from what the file holds.
        if let Some(ask) = ready.ask {
            self.ask(ask);
        }
        if let Ok(mut held) = self.held.lock() {
            *held = Holding {
                working: self.order.working(),
                why: self.order.held(),
            };
        }
        Ok(())
    }

    /// An event is only word that something changed at a path: what is
    /// there now decides. A group replaced at its path between two events
    /// is ended and the new one appears; an event about a group already
    /// replaced changes nothing.
    fn change(&mut self, change: Change, tree: &Tree) -> Result<(), String> {
        let now = now_ms();
        match change {
            Change::Appeared(rel) | Change::Removed(rel) => self.reconcile(rel, tree, now),
            Change::Lost => {
                let mut paths = tree.groups();
                paths.extend(self.live.keys().cloned());
                paths.sort();
                paths.dedup();
                for rel in paths {
                    self.reconcile(rel, tree, now)?;
                }
                Ok(())
            }
            Change::Unwatched(rel, error) => {
                self.events.record(
                    "host",
                    true,
                    format!(
                        "Host's meter cannot watch {}, so its groups are not measured: {error}",
                        rel.display()
                    ),
                );
                Ok(())
            }
        }
    }

    fn reconcile(&mut self, rel: PathBuf, tree: &Tree, now: u64) -> Result<(), String> {
        let there = tree.inode(&rel);
        let known = self.live.get(&rel).map(|live| live.inode);
        if known.is_some() && known != there {
            self.end(&rel, Some(now));
        }
        match there {
            Some(inode) if known != Some(inode) => self.appear(rel, inode, FoundBy::Event, now),
            _ => Ok(()),
        }
    }

    fn appear(&mut self, rel: PathBuf, inode: u64, found: FoundBy, at: u64) -> Result<(), String> {
        let live = self.live(&rel, inode, at);
        let line = GroupEvent::Appeared(GroupAppeared {
            v: RECORD_VERSION,
            group: live.group.clone(),
            at,
            path: rel.to_string_lossy().into_owned(),
            unit: live.unit.clone(),
            uid: live.uid,
            cadence: live.cadence,
            found,
        });
        self.store.group(&line).map_err(written)?;
        self.fold.sorting.group(&line);
        let sources = self.settings.sources.clone();
        let records = self.settings.records.clone();
        let private = self.settings.private.clone();
        let dir = self.settings.root.join(&rel);
        let after = self.settings.attribute_after;
        let (unit, group, done) = (live.unit.clone(), live.group.clone(), self.done.clone());
        let reads = self.reads.clone();
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let Ok(_turn) = reads.acquire_owned().await else {
                return;
            };
            if inode_at(&dir) != Some(inode) {
                return;
            }
            let attribution =
                attribution::attribute(&sources, &records, &private, &dir, &unit, &group, now_ms())
                    .await;
            let sample = cgroup::sample(&dir, &group, now_ms()).ok();
            // Read from the group it was meant for, not one that took its
            // path meanwhile; a group gone or replaced so soon has no
            // attribution.
            if inode_at(&dir) != Some(inode) {
                return;
            }
            let _ = done
                .send(Done::Attributed(Box::new((attribution, sample))))
                .await;
        });
        self.live.insert(rel, live);
        Ok(())
    }

    /// The group at `rel` is gone, seen at `at`.
    fn end(&mut self, rel: &Path, at: Option<u64>) {
        let Some(live) = self.live.remove(rel) else {
            return;
        };
        let noticed_at = at.unwrap_or_else(now_ms);
        self.gone.insert(
            live.group.clone(),
            Gone {
                at,
                noticed_at,
                last_sample_at: live.last_sample_at,
                held_peak: live.held_peak,
            },
        );
        self.ask_journal(
            live.group,
            rel,
            live.uid,
            live.since,
            noticed_at + ENDING_LATE_MS,
        );
    }

    /// Reads, a little later, what the journal says between `from` and
    /// `until` of the end of the group at `rel`. The window is this group's
    /// life, so the end of an earlier or later group of the same unit is
    /// not taken for its own.
    fn ask_journal(&self, group: String, rel: &Path, uid: Option<u32>, from: u64, until: u64) {
        let unit = unit(rel);
        let path = rel.to_string_lossy().into_owned();
        let journalctl = self.settings.journalctl.clone();
        let own = uid.is_none_or(|uid| uid == self.settings.uid);
        let (after, done, reads) = (
            self.settings.ending_after,
            self.done.clone(),
            self.reads.clone(),
        );
        tokio::spawn(async move {
            tokio::time::sleep(after).await;
            let ending = match journalctl {
                None => Measured::not("no journal on this node"),
                Some(_) if !own => Measured::not("another user's journal"),
                Some(journalctl) => {
                    let Ok(_turn) = reads.acquire_owned().await else {
                        return;
                    };
                    journal::ending(&journalctl, &unit, &path, from, until)
                        .await
                        .into()
                }
            };
            let _ = done.send(Done::Ended(group, ending)).await;
        });
    }

    /// Reads what each job holds now, for its peak. A job gone or replaced
    /// is left for its event or the next sample to end.
    fn hold(&mut self) {
        let jobs = |cadence| cadence == SampleCadence::Job;
        for (rel, live) in self.live.iter_mut().filter(|(_, l)| jobs(l.cadence)) {
            live.hold(&self.settings.root.join(rel));
        }
    }

    /// Reads each live group of `cadence`. One found gone, or replaced by
    /// another at its path, is ended.
    fn sample(&mut self, cadence: SampleCadence, tree: &Tree) -> Result<(), String> {
        let t = now_ms();
        let mut changed = Vec::new();
        let mut written_samples = Vec::new();
        for (rel, live) in self.live.iter_mut().filter(|(_, l)| l.cadence == cadence) {
            let dir = self.settings.root.join(rel);
            if inode_at(&dir) != Some(live.inode) {
                changed.push(rel.clone());
                continue;
            }
            match cgroup::sample(&dir, &live.group, t) {
                Ok(mut sample) if inode_at(&dir) == Some(live.inode) => {
                    if cadence == SampleCadence::Job {
                        live.held_peak = live.held_peak.max(sample.held());
                        sample.held_peak = live.held_peak;
                    }
                    self.store.sample(&sample).map_err(written)?;
                    live.last_sample_at = Some(t);
                    written_samples.push(sample);
                }
                Ok(_) | Err(cgroup::Gone) => changed.push(rel.clone()),
            }
        }
        for sample in written_samples {
            let ended = self.fold.sample(&sample);
            self.summed(ended)?;
        }
        for rel in changed {
            self.reconcile(rel, tree, t)?;
        }
        Ok(())
    }

    fn minute(&mut self, reading: &Reading, tree: &Tree) -> Result<(), String> {
        let now = now_ms();
        let minute = self.settings.minute.as_millis() as u64;
        if self
            .last_minute
            .is_some_and(|last| now.saturating_sub(last) < minute)
        {
            return Ok(());
        }
        self.last_minute = Some(now);
        self.sample(SampleCadence::Minute, tree)?;
        if !self.machine_pending {
            self.machine_pending = true;
            let slices = tree.slices(&self.settings.other_slices);
            let linux = machine::linux(now, &self.settings.proc, tree.root(), &slices, reading);
            let (powershell, done) = (self.settings.powershell.clone(), self.done.clone());
            tokio::spawn(async move {
                let windows = machine::windows(powershell.as_deref()).await;
                let _ = done
                    .send(Done::Machine(Box::new(linux.with(windows))))
                    .await;
            });
        }
        self.compress(now);
        Ok(())
    }

    /// Compresses, beside the loop, the day files before yesterday: the
    /// store may still add a late line to yesterday's.
    fn compress(&mut self, now: u64) {
        let before = store::day(now.saturating_sub(86_400_000));
        if self.compressed_before.as_ref() == Some(&before) {
            return;
        }
        self.compressed_before = Some(before.clone());
        let (dir, done) = (self.store.dir().to_owned(), self.done.clone());
        tokio::spawn(async move {
            let compressed =
                tokio::task::spawn_blocking(move || store::compress_closed(&dir, &before))
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|result| result.map_err(|error| error.to_string()));
            let _ = done.send(Done::Compressed(compressed)).await;
        });
    }

    fn write(&mut self, done: Done) -> Result<(), String> {
        match done {
            Done::Attributed(attributed) => {
                let (attribution, sample) = *attributed;
                self.store.attribution(&attribution).map_err(written)?;
                self.fold.sorting.attribution(&attribution);
                if let Some(sample) = sample {
                    self.store.sample(&sample).map_err(written)?;
                    let ended = self.fold.sample(&sample);
                    self.summed(ended)?;
                    let t = Some(sample.t);
                    if let Some(live) = self.live.values_mut().find(|l| l.group == sample.group) {
                        live.last_sample_at = live.last_sample_at.max(t);
                        if live.cadence == SampleCadence::Job {
                            live.held_peak = live.held_peak.max(sample.held());
                        }
                    } else if let Some(gone) = self.gone.get_mut(&sample.group) {
                        gone.last_sample_at = gone.last_sample_at.max(t);
                    }
                }
            }
            Done::Ended(group, ending) => {
                let Some(gone) = self.gone.remove(&group) else {
                    return Ok(());
                };
                let line = GroupEvent::Ended(GroupEnded {
                    v: RECORD_VERSION,
                    group,
                    at: gone.at,
                    noticed_at: gone.noticed_at,
                    last_sample_at: gone.last_sample_at,
                    held_peak: gone.held_peak,
                    ending,
                });
                self.store.group(&line).map_err(written)?;
                self.fold.sorting.group(&line);
            }
            Done::Machine(line) => {
                self.machine_pending = false;
                self.store.machine(&line).map_err(written)?;
                if let Measured::Value(w) = &line.windows
                    && let Ok(mut now) = self.windows.lock()
                {
                    let used = w.total.saturating_sub(w.available);
                    *now = Some((
                        line.t,
                        Usage {
                            used,
                            total: w.total,
                        },
                    ));
                }
                let ended = self.fold.machine(&line);
                self.summed(ended)?;
                let now = self.fold.current();
                if let Ok(mut hour) = self.hour.lock() {
                    *hour = now;
                }
            }
            Done::Hours(answer) => {
                if let Err(error) = &answer {
                    self.events.record(
                        "host",
                        true,
                        format!(
                            "Host's meter could not work out the machine's hours: {error}; \
                             tried again when this hour ends"
                        ),
                    );
                }
                self.order.answered(answer);
                self.keep_hours()?;
            }
            // A closed day left uncompressed loses nothing; it is said, and
            // tried again the next day.
            Done::Compressed(Err(error)) => self.events.record(
                "host",
                true,
                format!("Host's meter could not compress a closed day's records: {error}"),
            ),
            Done::Compressed(Ok(_)) => {}
        }
        Ok(())
    }
}

/// A group's unit: its path's last part.
fn unit(rel: &Path) -> String {
    rel.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A build's peak is shorter than the time between two samples; what
    /// could not be read, or is another job's, is no peak of it.
    #[test]
    fn a_jobs_peak_is_the_most_of_every_read_of_it() {
        let dir = ahjo_testkit::fresh_dir("meter-live-peak");
        std::fs::create_dir_all(&dir).unwrap();
        let stat = |text: &str| std::fs::write(dir.join("memory.stat"), text).unwrap();
        let mut live = Live {
            group: "g".into(),
            inode: inode_at(&dir).unwrap(),
            unit: "heavy-1.scope".into(),
            uid: None,
            cadence: SampleCadence::Job,
            since: 0,
            last_sample_at: None,
            held_peak: None,
        };
        live.hold(&dir);
        assert_eq!(live.held_peak, None);
        stat("anon 700\nfile 9000\nkernel 30\nshmem 5\n");
        live.hold(&dir);
        stat("anon 100\nfile 9000\nkernel 30\nshmem 5\n");
        live.hold(&dir);
        assert_eq!(live.held_peak, Some(735));
        // Cut short: no shared memory is said, which is not none.
        stat("anon 99999\nfile 9000\nkernel 30\n");
        live.hold(&dir);
        assert_eq!(live.held_peak, Some(735));
        stat("anon 99999\nfile 9000\nkernel 30\nshmem 5\n");
        live.inode += 1;
        live.hold(&dir);
        assert_eq!(live.held_peak, Some(735));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
