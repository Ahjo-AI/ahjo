//! The machine's load hour by hour, worked out from the records: who used
//! the processor and Linux memory, in five groups ([`LoadGroup`]), and the
//! hour's peaks. One [`Fold`] takes the records' lines in time order and
//! gives each hour as it ends ([`HourLoad`]); the meter feeds it the lines
//! it writes, and [`work_out`] feeds it lines read back from the day
//! files, for hours the meter did not see whole and for one hour opened
//! minute by minute.
//!
//! - **Memory** is a group's anonymous, shared and kernel memory; its page
//!   cache is the kernel's to take back, and is in no part: the machine's
//!   use is its total less what it has available.
//!   At each machine line every group's latest sample is summed, and the
//!   hour is the average of those sums: a job that ran for five minutes
//!   counts for five minutes, not for its own average over the hour. When
//!   the groups sum to more than the machine said it used, each is scaled
//!   down to it, so the groups together never hold more than the machine.
//! - **Processor** is the difference of each group's CPU time between two
//!   of its samples, counted in the hour of the later one, as a share of
//!   the machine's own CPU time then.
//! - What no group holds is [`LoadGroup::System`]: the machine's reading
//!   less the groups'.
//! - Two readings further apart than [`GAP_MS`] (the node was down) are
//!   not differenced: that time is lost, never spread over a minute.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

use ahjo_host_contract::record::{
    GroupAttribution, GroupEvent, GroupSample, HOURS_VERSION, HourLoad, LinuxMemory, LoadGroup,
    LoadUse, MachineSample, Measured, MinuteLoad, PRIVATE_FOLDER,
};

pub const HOUR_MS: u64 = 3_600_000;

/// Readings further apart than this are not differenced.
pub const GAP_MS: u64 = 5 * 60_000;

/// How old a group's latest sample may be and still count at a machine
/// line: a minute's groups are read with the machine, about once a minute.
const FRESH_MS: u64 = 70_000;

/// The names kept in each group of an hour; the rest are summed as one.
const NAMED: usize = 8;

/// The name the rest of a group's users are summed under.
pub const THE_REST: &str = "other";

pub fn hour_of(t: u64) -> u64 {
    t - t % HOUR_MS
}

/// The name a heavy job under a private workspace is told by: what is
/// recorded for its folder, so a job recorded so is told the same.
pub const PRIVATE_JOB: &str = PRIVATE_FOLDER;

/// The name a heavy job is told by when nothing else may name it.
pub const HEAVY_JOB: &str = "heavy job";

pub use ahjo_node_kit::private::PrivateList;
use ahjo_node_kit::private::PrivateRoots;

/// What may name a heavy job by its project folder.
#[derive(Clone, Debug)]
pub enum Privacy {
    /// The private roots: a job whose folder is at or below one is told
    /// as [`PRIVATE_JOB`], and the others by their folder's name.
    Roots(Vec<PathBuf>),
    /// The list did not read, and why: no job is named by its folder.
    Unread(String),
}

impl Default for Privacy {
    fn default() -> Privacy {
        Privacy::Unread("no list of private workspaces was given".into())
    }
}

impl Privacy {
    /// The roots `list` names, as the processes read them, each also as
    /// its real path when it is a link: a job's folder is its real path.
    /// Only the list and the roots themselves are looked at, never
    /// anything under a root.
    pub fn read(list: &PrivateList) -> Privacy {
        match list.read().known() {
            Ok(roots) => Privacy::Roots(roots.to_vec()),
            Err(why) => Privacy::Unread(why.to_owned()),
        }
    }

    /// Why no heavy job is named by its folder, when none is.
    pub fn unread(&self) -> Option<&str> {
        match self {
            Privacy::Roots(_) => None,
            Privacy::Unread(why) => Some(why),
        }
    }

    /// Whether a job in `folder` may be named: the list reads, and the
    /// folder is neither under a private root nor above one. A folder
    /// above one may be all that was found of a job inside the root. One
    /// recorded as [`PRIVATE_FOLDER`] never is, whatever the list says now.
    pub fn may_name(&self, folder: &str) -> bool {
        if folder == PRIVATE_FOLDER {
            return false;
        }
        let folder = Path::new(folder);
        match self {
            Privacy::Roots(roots) => !roots
                .iter()
                .any(|root| folder.starts_with(root) || root.starts_with(folder)),
            Privacy::Unread(_) => false,
        }
    }

    /// Whether a session's name holds a private root's folder name as a
    /// word, or may, while the list does not read.
    pub fn in_session_name(&self, name: &str) -> bool {
        match self {
            Privacy::Roots(roots) => {
                let roots = PrivateRoots::named(roots.clone());
                crate::host::processes::private::holds(&roots, None, name, "")
            }
            Privacy::Unread(_) => true,
        }
    }

    /// The name a heavy job in `folder` is told by: its folder's own name
    /// when no private root holds it, compared component by component
    /// and never by looking at the disk.
    pub fn job_name(&self, folder: Option<&str>, program: Option<&str>) -> String {
        let Privacy::Roots(roots) = self else {
            return HEAVY_JOB.into();
        };
        match folder {
            Some(folder) if roots.iter().any(|root| Path::new(folder).starts_with(root)) => {
                PRIVATE_JOB.into()
            }
            Some(folder) => Path::new(folder)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| HEAVY_JOB.into()),
            None => program.map_or_else(|| HEAVY_JOB.into(), str::to_owned),
        }
    }
}

/// Who a group belongs to, from its `appeared` line and its attribution.
#[derive(Default)]
pub struct Sorting {
    groups: HashMap<String, Known>,
    /// When each ended group was seen to go.
    ended: HashMap<String, u64>,
    privacy: Privacy,
    /// Where the privacy is read again from, as each hour ends.
    list: Option<PrivateList>,
}

#[derive(Default)]
struct Known {
    path: String,
    unit: String,
    harness: Option<String>,
    program: Option<String>,
    /// The project folder, whole: only [`Privacy`] says what of it shows.
    project: Option<String>,
}

impl Sorting {
    /// What the groups' and attribution records say of the groups alive at
    /// `from` or after, heavy jobs named as the private list allows. Both
    /// records only grow, so they are read a line at a time and a group
    /// that ended before `from` is let go at its end: a start holds the
    /// groups alive now, however long the records are, and an old hour
    /// those that appeared since.
    pub fn read(dir: &Path, list: &PrivateList, from: u64) -> io::Result<Sorting> {
        let mut sorting = Sorting::default().private(list);
        each_line(&dir.join("groups.jsonl"), |line| {
            let Ok(event) = serde_json::from_str::<GroupEvent>(line) else {
                return;
            };
            sorting.group(&event);
            match event {
                GroupEvent::Started(_) => sorting.forget_before(from),
                GroupEvent::Ended(ended) if ended.noticed_at < from => {
                    sorting.forget(&ended.group);
                }
                _ => {}
            }
        })?;
        each_line(&dir.join("attribution.jsonl"), |line| {
            if let Ok(attribution) = serde_json::from_str::<GroupAttribution>(line)
                && sorting.groups.contains_key(&attribution.group)
            {
                sorting.attribution(&attribution);
            }
        })?;
        Ok(sorting)
    }

    /// Names heavy jobs as `list` allows, read again as each hour ends.
    pub fn private(mut self, list: &PrivateList) -> Sorting {
        self.privacy = Privacy::read(list);
        self.list = Some(list.clone());
        self
    }

    fn reread_privacy(&mut self) {
        if let Some(list) = &self.list {
            self.privacy = Privacy::read(list);
        }
    }

    pub fn group(&mut self, event: &GroupEvent) {
        match event {
            // A group the meter did not go on with ended in the gap: a node
            // that stopped again before writing its end never will.
            GroupEvent::Started(started) => {
                let on: HashSet<&str> = started
                    .continuing
                    .iter()
                    .map(|open| open.group.as_str())
                    .collect();
                for group in self.groups.keys() {
                    if !on.contains(group.as_str()) {
                        self.ended.entry(group.clone()).or_insert(started.at);
                    }
                }
            }
            GroupEvent::Appeared(appeared) => {
                // A start that missed it had it ended.
                self.ended.remove(&appeared.group);
                let known = self.groups.entry(appeared.group.clone()).or_default();
                known.path = appeared.path.clone();
                known.unit = appeared.unit.clone();
            }
            GroupEvent::Ended(ended) => {
                self.ended.insert(ended.group.clone(), ended.noticed_at);
            }
        }
    }

    pub fn attribution(&mut self, a: &GroupAttribution) {
        let known = self.groups.entry(a.group.clone()).or_default();
        if let Some(session) = a.session.value() {
            known.harness = session.harness.clone();
        }
        known.program = a.program.value().cloned();
        known.project = a.project_folder.value().cloned();
    }

    /// Forgets the groups that ended before `t`.
    pub fn forget_before(&mut self, t: u64) {
        let gone: Vec<String> = self
            .ended
            .iter()
            .filter(|(_, at)| **at < t)
            .map(|(group, _)| group.clone())
            .collect();
        for group in gone {
            self.forget(&group);
        }
    }

    fn forget(&mut self, group: &str) {
        self.ended.remove(group);
        self.groups.remove(group);
    }

    fn gone_by(&self, group: &str, t: u64) -> bool {
        self.ended.get(group).is_some_and(|at| *at <= t)
    }

    /// The group and the name a group's use is told under.
    pub fn who(&self, group: &str) -> (LoadGroup, String) {
        let Some(known) = self.groups.get(group) else {
            return (LoadGroup::Services, THE_REST.into());
        };
        let in_slice = |slice: &str| known.path.split('/').any(|part| part == slice);
        if super::is_job(&known.path) {
            let name = self
                .privacy
                .job_name(known.project.as_deref(), known.program.as_deref());
            return (LoadGroup::HeavyJobs, name);
        }
        if let Some(harness) = &known.harness {
            return (LoadGroup::AgentHarnesses, harness_name(harness));
        }
        if in_slice("agents.slice") {
            return (LoadGroup::AgentHarnesses, "other agent work".into());
        }
        if let Some(desk) = known
            .unit
            .strip_prefix("desk@")
            .and_then(|rest| rest.strip_suffix(".service"))
        {
            return (LoadGroup::Desks, desk.to_owned());
        }
        (LoadGroup::Services, unit_name(&known.unit))
    }
}

/// A harness as people call it.
fn harness_name(harness: &str) -> String {
    match harness {
        "claude-code" => "Claude Code",
        "openai-codex" => "Codex",
        "grok-build" => "Grok",
        "antigravity" => "Antigravity",
        "freehand" => "Freehand",
        "pi" => "Pi",
        other => other,
    }
    .to_owned()
}

/// A unit without its kind and the numbers that tell one run from the
/// next: `sccache-4226.scope` is `sccache`, an app's scope its app.
fn unit_name(unit: &str) -> String {
    let stem = unit
        .rsplit_once('.')
        .filter(|(_, kind)| matches!(*kind, "service" | "scope" | "socket" | "slice"))
        .map_or(unit, |(stem, _)| stem);
    let mut parts: Vec<&str> = stem.split('-').collect();
    while parts.len() > 1
        && parts
            .last()
            .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        parts.pop();
    }
    let name = parts.join("-");
    // `app-com.google.Chrome` is Chrome.
    match name.strip_prefix("app-") {
        Some(app) => app.rsplit('.').next().unwrap_or(app).to_owned(),
        None => name,
    }
}

/// A group's last sample.
struct Last {
    t: u64,
    cpu: Option<u64>,
    memory: Option<u64>,
}

/// The machine's last line's counters.
struct MachineLast {
    t: u64,
    busy: Option<u64>,
    total: Option<u64>,
    waiting: Option<(u64, u64)>,
    oom: Option<u64>,
}

/// One hour as far as it has gone.
struct Hour {
    start: u64,
    anchors: u32,
    busy_us: u64,
    total_us: u64,
    processor_peak: Option<f32>,
    linux_sum: u128,
    linux_n: u32,
    linux_peak: Option<u64>,
    linux_total: Option<u64>,
    file_cache_sum: u128,
    file_cache_n: u32,
    windows_sum: u128,
    windows_n: u32,
    windows_peak: Option<u64>,
    windows_total: Option<u64>,
    graphics_sum: f64,
    graphics_n: u32,
    graphics_peak: Option<f32>,
    waiting_peak: Option<f32>,
    oom_kills: u32,
    /// Each group's CPU time and the sum of its memory at each machine line.
    cpu: HashMap<String, u64>,
    memory: HashMap<String, u128>,
}

impl Hour {
    fn new(start: u64) -> Hour {
        Hour {
            start,
            anchors: 0,
            busy_us: 0,
            total_us: 0,
            processor_peak: None,
            linux_sum: 0,
            linux_n: 0,
            linux_peak: None,
            linux_total: None,
            file_cache_sum: 0,
            file_cache_n: 0,
            windows_sum: 0,
            windows_n: 0,
            windows_peak: None,
            windows_total: None,
            graphics_sum: 0.,
            graphics_n: 0,
            graphics_peak: None,
            waiting_peak: None,
            oom_kills: 0,
            cpu: HashMap::new(),
            memory: HashMap::new(),
        }
    }

    fn summary(&self, sorting: &Sorting) -> HourLoad {
        let share = |us: u64| {
            if self.total_us == 0 {
                0.
            } else {
                us as f32 / self.total_us as f32 * 100.
            }
        };
        let average = |sum: u128, n: u32| (n > 0).then(|| (sum / u128::from(n)) as u64);
        let linux = average(self.linux_sum, self.linux_n);
        let mut by: BTreeMap<(LoadGroup, String), (u64, u128)> = BTreeMap::new();
        for (group, us) in &self.cpu {
            by.entry(sorting.who(group)).or_default().0 += us;
        }
        for (group, sum) in &self.memory {
            by.entry(sorting.who(group)).or_default().1 += sum;
        }
        let mut uses: Vec<LoadUse> = by
            .into_iter()
            .map(|((group, name), (us, sum))| LoadUse {
                group,
                name,
                processor: share(us),
                memory: average(sum, self.anchors).unwrap_or(0),
            })
            .filter(|u| u.processor > 0. || u.memory > 0)
            .collect();
        let weight = |u: &LoadUse| {
            u.processor / 100.
                + self
                    .linux_total
                    .map_or(0., |total| u.memory as f32 / total.max(1) as f32)
        };
        uses.sort_by(|a, b| a.group.cmp(&b.group).then(weight(b).total_cmp(&weight(a))));
        let mut kept: Vec<LoadUse> = vec![];
        for u in uses {
            let named = kept.iter().filter(|k| k.group == u.group).count();
            if named < NAMED {
                kept.push(u);
                continue;
            }
            match kept
                .iter_mut()
                .find(|k| k.group == u.group && k.name == THE_REST)
            {
                Some(rest) => {
                    rest.processor += u.processor;
                    rest.memory += u.memory;
                }
                None => {
                    // The lightest named one makes room for the rest.
                    let at = kept
                        .iter()
                        .rposition(|k| k.group == u.group)
                        .expect("a group with names has a last one");
                    let lightest = &mut kept[at];
                    lightest.processor += u.processor;
                    lightest.memory += u.memory;
                    lightest.name = THE_REST.into();
                }
            }
        }
        let processor = (self.total_us > 0).then(|| share(self.busy_us));
        let groups_processor: f32 = kept.iter().map(|u| u.processor).sum();
        let groups_memory: u64 = kept.iter().map(|u| u.memory).sum();
        let system = LoadUse {
            group: LoadGroup::System,
            name: "system".into(),
            processor: processor.map_or(0., |p| (p - groups_processor).max(0.)),
            memory: linux.map_or(0, |l| l.saturating_sub(groups_memory)),
        };
        if system.processor > 0. || system.memory > 0 {
            kept.push(system);
        }
        HourLoad {
            v: HOURS_VERSION,
            hour: self.start,
            minutes: self.anchors,
            processor_peak: self.processor_peak,
            processor,
            linux_peak: self.linux_peak,
            linux,
            linux_total: self.linux_total,
            // Only when every line with the memory carried the cache: an
            // average over part of the hour (the hour the node was
            // upgraded) set on the whole hour's used memory could pass
            // the total.
            linux_file_cache: (self.file_cache_n == self.linux_n)
                .then(|| average(self.file_cache_sum, self.file_cache_n))
                .flatten(),
            windows_peak: self.windows_peak,
            windows: average(self.windows_sum, self.windows_n),
            windows_total: self.windows_total,
            graphics_peak: self.graphics_peak,
            graphics: (self.graphics_n > 0)
                .then(|| (self.graphics_sum / f64::from(self.graphics_n)) as f32),
            waiting_peak: self.waiting_peak,
            oom_kills: self.oom_kills,
            uses: kept,
        }
    }
}

fn max_f(a: Option<f32>, b: f32) -> Option<f32> {
    Some(a.map_or(b, |a| a.max(b)))
}

fn index(group: LoadGroup) -> usize {
    LoadGroup::ALL
        .iter()
        .position(|g| *g == group)
        .expect("every group is in ALL")
}

/// The records' lines, in time order, summed up an hour at a time.
pub struct Fold {
    pub sorting: Sorting,
    groups: HashMap<String, Last>,
    machine: Option<MachineLast>,
    hour: Option<Hour>,
    /// Each minute, when an hour is opened minute by minute: the CPU time
    /// of each group since the last machine line.
    minutes: Option<(Vec<MinuteLoad>, HashMap<String, u64>)>,
}

impl Fold {
    pub fn new(sorting: Sorting) -> Fold {
        Fold {
            sorting,
            groups: HashMap::new(),
            machine: None,
            hour: None,
            minutes: None,
        }
    }

    /// Keeps each minute as well, for [`Fold::take_minutes`].
    pub fn by_minute(mut self) -> Fold {
        self.minutes = Some((vec![], HashMap::new()));
        self
    }

    pub fn take_minutes(&mut self) -> Vec<MinuteLoad> {
        self.minutes
            .as_mut()
            .map(|(minutes, _)| std::mem::take(minutes))
            .unwrap_or_default()
    }

    /// The hour `t` falls in; the one before, ended, when `t` starts a new one.
    fn roll(&mut self, t: u64) -> Option<HourLoad> {
        let start = hour_of(t);
        match &self.hour {
            Some(hour) if hour.start >= start => None,
            _ => {
                self.sorting.reread_privacy();
                let ended = self
                    .hour
                    .replace(Hour::new(start))
                    .map(|h| h.summary(&self.sorting));
                // An hour that ended is told from what the groups were
                // then; groups gone long before are forgotten, and so is
                // a group's last sample once it is too old to difference.
                let before = start.saturating_sub(HOUR_MS);
                self.sorting.forget_before(before);
                self.groups.retain(|_, last| last.t + GAP_MS >= start);
                ended
            }
        }
    }

    /// The hour so far.
    pub fn current(&self) -> Option<HourLoad> {
        self.hour.as_ref().map(|h| h.summary(&self.sorting))
    }

    /// Ends the hour being summed.
    pub fn finish(&mut self) -> Option<HourLoad> {
        self.hour.take().map(|h| h.summary(&self.sorting))
    }

    pub fn sample(&mut self, s: &GroupSample) -> Option<HourLoad> {
        let ended = self.roll(s.t);
        let cpu = s.cpu_usec.value().copied();
        let parts = [&s.anon, &s.shmem, &s.kernel];
        let memory = parts
            .iter()
            .any(|p| p.value().is_some())
            .then(|| parts.iter().filter_map(|p| p.value()).sum());
        let before = self.groups.insert(
            s.group.clone(),
            Last {
                t: s.t,
                cpu,
                memory,
            },
        );
        if let (Some(before), Some(now)) = (before, cpu)
            && let Some(was) = before.cpu
            && now >= was
            && s.t.saturating_sub(before.t) <= GAP_MS
        {
            let used = now - was;
            let hour = self.hour.as_mut().expect("rolled above");
            *hour.cpu.entry(s.group.clone()).or_default() += used;
            if let Some((_, since)) = &mut self.minutes {
                *since.entry(s.group.clone()).or_default() += used;
            }
        }
        ended
    }

    pub fn machine(&mut self, m: &MachineSample) -> Option<HourLoad> {
        let ended = self.roll(m.t);
        let wsl = m.wsl.value();
        let used = wsl.map(|w| w.used());
        let cpu = m.cpu.value();
        let pressure = m.pressure.value();
        let kills: Vec<u64> = ["user.slice", "system.slice"]
            .iter()
            .filter_map(|slice| {
                m.slices
                    .get(*slice)
                    .and_then(Measured::value)
                    .and_then(|s| s.oom_kills.value().copied())
            })
            .collect();
        let oom = (!kills.is_empty()).then(|| kills.iter().sum::<u64>());
        let now = MachineLast {
            t: m.t,
            busy: cpu.map(|c| c.busy_usec),
            total: cpu.map(|c| c.total_usec),
            waiting: pressure.map(|p| (p.memory_some_us, p.io_some_us)),
            oom,
        };
        let before = self
            .machine
            .replace(now)
            .filter(|b| m.t.saturating_sub(b.t) <= GAP_MS && m.t > b.t);
        let now = self.machine.as_ref().expect("replaced above");
        let hour = self.hour.as_mut().expect("rolled above");
        let mut minute = MinuteLoad {
            t: m.t,
            processor: None,
            linux: used,
            linux_file_cache: wsl.and_then(LinuxMemory::file_cache_given_back),
            windows: None,
            graphics: None,
            waiting: None,
            oom_kills: 0,
            processor_by: [0.; 5],
            memory_by: [0; 5],
        };
        let mut minute_total = 0;
        if let Some(b) = &before {
            if let (Some(busy), Some(total), Some(was_busy), Some(was_total)) =
                (now.busy, now.total, b.busy, b.total)
                && total > was_total
                && busy >= was_busy
            {
                let (busy, total) = (busy - was_busy, total - was_total);
                hour.busy_us += busy;
                hour.total_us += total;
                minute_total = total;
                let share = busy as f32 / total as f32 * 100.;
                hour.processor_peak = max_f(hour.processor_peak, share);
                minute.processor = Some(share);
            }
            if let (Some((mem, io)), Some((was_mem, was_io))) = (now.waiting, b.waiting)
                && mem >= was_mem
                && io >= was_io
            {
                let elapsed_us = (m.t - b.t) as f32 * 1000.;
                let share = ((mem - was_mem).max(io - was_io) as f32 / elapsed_us * 100.).min(100.);
                hour.waiting_peak = max_f(hour.waiting_peak, share);
                minute.waiting = Some(share);
            }
            if let (Some(oom), Some(was)) = (now.oom, b.oom) {
                // The counters start again with the machine.
                let kills = if oom >= was { oom - was } else { oom };
                hour.oom_kills += kills as u32;
                minute.oom_kills = kills as u32;
            }
        }
        if let Some(w) = wsl {
            let used = w.used();
            hour.linux_sum += u128::from(used);
            hour.linux_n += 1;
            hour.linux_peak = Some(hour.linux_peak.map_or(used, |p| p.max(used)));
            hour.linux_total = Some(w.total);
            if let Some(cache) = w.file_cache_given_back() {
                hour.file_cache_sum += u128::from(cache);
                hour.file_cache_n += 1;
            }
        }
        if let Some(w) = m.windows.value() {
            let used = w.total.saturating_sub(w.available);
            hour.windows_sum += u128::from(used);
            hour.windows_n += 1;
            hour.windows_peak = Some(hour.windows_peak.map_or(used, |p| p.max(used)));
            hour.windows_total = Some(w.total);
            minute.windows = Some(used);
        }
        if let Some(busy) = m
            .gpu
            .value()
            .and_then(|gpus| gpus.iter().filter_map(|g| g.util).reduce(f32::max))
        {
            hour.graphics_sum += f64::from(busy);
            hour.graphics_n += 1;
            hour.graphics_peak = max_f(hour.graphics_peak, busy);
            minute.graphics = Some(busy);
        }
        // Each group's memory now, scaled to the machine's when they sum
        // to more than it.
        let held: Vec<(&String, u64)> = self
            .groups
            .iter()
            .filter(|(group, last)| last.t + FRESH_MS >= m.t && !self.sorting.gone_by(group, m.t))
            .filter_map(|(group, last)| Some((group, last.memory?)))
            .collect();
        let sum: u64 = held.iter().map(|(_, bytes)| bytes).sum();
        let scale = match used {
            Some(used) if sum > used => used as f64 / sum as f64,
            _ => 1.,
        };
        hour.anchors += 1;
        for (group, bytes) in held {
            let bytes = (bytes as f64 * scale) as u64;
            *hour.memory.entry(group.clone()).or_default() += u128::from(bytes);
            if self.minutes.is_some() {
                minute.memory_by[index(self.sorting.who(group).0)] += bytes;
            }
        }
        if let Some((minutes, since)) = &mut self.minutes {
            for (group, us) in since.drain() {
                if minute_total > 0 {
                    minute.processor_by[index(self.sorting.who(&group).0)] +=
                        us as f32 / minute_total as f32 * 100.;
                }
            }
            let system = index(LoadGroup::System);
            let groups_cpu: f32 = minute.processor_by.iter().sum();
            minute.processor_by[system] = minute.processor.map_or(0., |p| (p - groups_cpu).max(0.));
            let groups_memory: u64 = minute.memory_by.iter().sum();
            minute.memory_by[system] = used.map_or(0, |u| u.saturating_sub(groups_memory));
            minutes.push(minute);
        }
        ended
    }
}

/// A line of the records, for reading them back in time order.
enum Line {
    Sample(Box<GroupSample>),
    Machine(Box<MachineSample>),
}

impl Line {
    fn t(&self) -> u64 {
        match self {
            Line::Sample(s) => s.t,
            Line::Machine(m) => m.t,
        }
    }
}

/// The UTC date of `t`: `2026-12-11`.
pub fn day(t: u64) -> String {
    jiff::Timestamp::from_millisecond(t as i64)
        .map(|at| at.strftime("%Y-%m-%d").to_string())
        .unwrap_or_else(|_| "unknown".into())
}

/// The lines of a file, plain or as its `.gz`; none when it is not there.
fn lines(path: &Path) -> io::Result<Vec<String>> {
    let mut out = vec![];
    each_line(path, |line| out.push(line.to_owned()))?;
    Ok(out)
}

/// Gives `take` each line of a file, plain or as its `.gz`, and says
/// whether it was read to its end: not when it is not there or breaks off.
pub(crate) fn each_line(path: &Path, take: impl FnMut(&str)) -> io::Result<bool> {
    let reader: Box<dyn Read> = match std::fs::File::open(path) {
        Ok(file) => Box::new(file),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let packed = path.with_extension("jsonl.gz");
            match std::fs::File::open(&packed) {
                Ok(file) => Box::new(flate2::read::GzDecoder::new(file)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
                Err(error) => return Err(error),
            }
        }
        Err(error) => return Err(error),
    };
    // A file that cannot be read on (a broken packed day) ends.
    Ok(each_line_of(reader, take).is_ok())
}

/// Gives `take` each line from where `reader` is to its end, holding one
/// at a time.
pub(super) fn each_line_of(reader: impl Read, mut take: impl FnMut(&str)) -> io::Result<()> {
    let mut reader = BufReader::with_capacity(256 * 1024, reader);
    let mut line = vec![];
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        // A line cut within a character is skipped; the rest are read.
        if let Ok(text) = std::str::from_utf8(line.strip_suffix(b"\n").unwrap_or(&line)) {
            take(text);
        }
    }
}

/// A line's `t`, read without parsing the whole line.
fn quick_t(line: &str) -> Option<u64> {
    let at = line.find("\"t\":")? + 4;
    let digits: String = line[at..]
        .chars()
        .skip_while(|c| *c == ' ')
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().ok()
}

/// The hours from `from` up to `until` (both on the hour), worked out from
/// the records in `dir`, with each minute when `by_minute`. An hour with
/// no machine line is told with `minutes: 0`.
pub fn work_out(
    dir: &Path,
    private: &PrivateList,
    from: u64,
    until: u64,
    by_minute: bool,
) -> io::Result<(Vec<HourLoad>, Vec<MinuteLoad>)> {
    // A few minutes before, for counters to difference from.
    let lead = from.saturating_sub(GAP_MS);
    let mut fold = Fold::new(Sorting::read(dir, private, lead)?);
    if by_minute {
        fold = fold.by_minute();
    }
    let mut hours: BTreeMap<u64, HourLoad> = BTreeMap::new();
    let keep = |load: Option<HourLoad>, hours: &mut BTreeMap<u64, HourLoad>| {
        if let Some(load) = load.filter(|l| l.hour >= from && l.hour < until) {
            hours.insert(load.hour, load);
        }
    };
    let mut days: Vec<String> = vec![];
    let mut t = lead;
    while t < until {
        let d = day(t);
        if days.last() != Some(&d) {
            days.push(d);
        }
        t += HOUR_MS;
    }
    for d in days {
        let mut read: Vec<Line> = vec![];
        for (kind, machine) in [("series", false), ("machine", true)] {
            for line in lines(&dir.join(kind).join(format!("{d}.jsonl")))? {
                if !quick_t(&line).is_some_and(|t| t >= lead && t < until) {
                    continue;
                }
                let parsed = if machine {
                    serde_json::from_str(&line)
                        .ok()
                        .map(|m| Line::Machine(Box::new(m)))
                } else {
                    serde_json::from_str(&line)
                        .ok()
                        .map(|s| Line::Sample(Box::new(s)))
                };
                read.extend(parsed);
            }
        }
        read.sort_by_key(Line::t);
        for line in read {
            let ended = match &line {
                Line::Sample(s) => fold.sample(s),
                Line::Machine(m) => fold.machine(m),
            };
            keep(ended, &mut hours);
        }
    }
    keep(fold.finish(), &mut hours);
    let mut minutes = fold.take_minutes();
    minutes.retain(|m| m.t >= from && m.t < until);
    let mut start = from;
    while start < until {
        hours.entry(start).or_insert_with(|| empty_hour(start));
        start += HOUR_MS;
    }
    Ok((hours.into_values().collect(), minutes))
}

/// The hours `hours.jsonl` holds at this version, by their start.
pub fn summed(dir: &Path) -> io::Result<HashSet<u64>> {
    Ok(lines(&dir.join(HOURS))?
        .iter()
        .filter_map(|line| serde_json::from_str::<HourLoad>(line).ok())
        .filter(|h| h.v == HOURS_VERSION)
        .map(|h| h.hour)
        .collect())
}

pub const HOURS: &str = "hours.jsonl";

/// The first day the machine's records hold, as its first moment.
pub fn first_day(dir: &Path) -> io::Result<Option<u64>> {
    let mut first: Option<String> = None;
    let entries = match std::fs::read_dir(dir.join("machine")) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if let Some(d) = name.split('.').next().filter(|d| d.len() == 10)
            && first.as_deref().is_none_or(|f| d < f)
        {
            first = Some(d.to_owned());
        }
    }
    Ok(first.and_then(|d| {
        jiff::civil::Date::strptime("%Y-%m-%d", &d)
            .ok()?
            .to_zoned(jiff::tz::TimeZone::UTC)
            .ok()
            .map(|z| z.timestamp().as_millisecond() as u64)
    }))
}

/// An hour nothing was recorded in: the machine was off or asleep.
pub fn empty_hour(hour: u64) -> HourLoad {
    Hour::new(hour).summary(&Sorting::default())
}

/// The hours after the last in `hours.jsonl` (at this version) and before
/// `before`, worked out from the day files: what a start fills in. An
/// hour they hold nothing of comes back empty, so once written the file
/// has no holes and the next start wants only what came after.
pub fn missing(dir: &Path, private: &PrivateList, before: u64) -> io::Result<Vec<HourLoad>> {
    let from = match summed(dir)?.into_iter().max() {
        Some(last) => last + HOUR_MS,
        None => match first_day(dir)? {
            Some(first) => first,
            None => return Ok(vec![]),
        },
    };
    // Longer than this, the clock jumped: the gap stays.
    let from = from.max(before.saturating_sub(super::order::MOST_GAP));
    if from >= before {
        return Ok(vec![]);
    }
    Ok(work_out(dir, private, from, before, false)?.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_unit_is_named_without_its_kind_and_run_numbers() {
        assert_eq!(unit_name("sccache-4226.scope"), "sccache");
        assert_eq!(unit_name("korpi-feedback.service"), "korpi-feedback");
        assert_eq!(unit_name("app-com.google.Chrome-12.scope"), "Chrome");
        assert_eq!(
            unit_name("ahjo-test-host-service-unit-3724049-0.service"),
            "ahjo-test-host-service-unit"
        );
        assert_eq!(unit_name("session-3.scope"), "session");
    }

    fn sample(group: &str, t: u64) -> GroupSample {
        serde_json::from_value(serde_json::json!({"v": 1, "group": group, "t": t,
            "current": 1, "memory_peak": 1, "anon": 1, "shmem": 0, "kernel": 0, "file": 0,
            "file_mapped": 0, "swap": 0, "swap_peak": 0, "ceiling": null, "ceiling_hits": 0,
            "oom_kills": 0, "refaults_file": 0, "major_faults": 0, "mem_pressure_some_us": 0,
            "mem_pressure_full_us": 0, "io_pressure_some_us": 0, "cpu_usec": t, "pids": 1}))
        .unwrap()
    }

    /// A group's last sample is let go once it is too old to difference,
    /// so a meter that runs for weeks keeps only the groups of its hour.
    #[test]
    fn a_group_long_quiet_is_let_go() {
        let mut fold = Fold::new(Sorting::default());
        fold.sample(&sample("short", 10 * HOUR_MS));
        for m in 0..(3 * 60) {
            fold.sample(&sample("long", 10 * HOUR_MS + m * 60_000));
        }
        assert!(fold.groups.contains_key("long"));
        assert!(!fold.groups.contains_key("short"));
    }

    /// The groups' records only grow; what a start holds of them does not:
    /// a group gone before the hours to sum is let go, with its end written
    /// or, when the node stopped before writing it, by the next start. One
    /// alive since long before keeps its name and harness.
    #[test]
    fn only_the_groups_of_the_hours_to_sum_are_held() {
        let dir = ahjo_testkit::fresh_dir("meter-hours-sorting");
        std::fs::create_dir_all(&dir).unwrap();
        let from = 10 * HOUR_MS;
        let appeared = |group: &str, at: u64| {
            serde_json::json!({"event": "appeared", "v": 1, "group": group, "at": at,
                "path": format!("user.slice/{group}.service"), "unit": format!("{group}.service"),
                "uid": 1000, "cadence": "minute", "found": "event"})
        };
        let ended = |group: &str, at: u64| {
            serde_json::json!({"event": "ended", "v": 1, "group": group, "at": at,
                "noticed_at": at, "last_sample_at": at, "ending": {"not_measured": "x"}})
        };
        let started = |at: u64, on: &[&str]| {
            let on: Vec<_> = on
                .iter()
                .map(|g| serde_json::json!({"group": g, "path": format!("user.slice/{g}.service")}))
                .collect();
            serde_json::json!({"event": "started", "v": 1, "at": at, "node": "n", "build": "b",
                "boot_id": "b", "gap_from": null, "continuing": on})
        };
        let groups = [
            started(1, &[]),
            appeared("long", 2),
            appeared("gone", 2),
            appeared("end-never-written", 2),
            ended("gone", 3),
            started(4, &["long"]),
            appeared("in-the-hours", 5),
            ended("in-the-hours", from),
        ];
        let who = ["long", "gone", "end-never-written", "in-the-hours"].map(|group| {
            serde_json::json!({"v": 1, "group": group, "at": 6, "pid": 1, "program": "x",
                "user": {"uid": 1000, "name": null}, "project_folder": "/srv/x",
                "session": {"name": "s", "tmux_id": "$1", "harness": "pi", "key": null},
                "heavy": null, "gpu": null})
        });
        let text = |lines: &[serde_json::Value]| -> String {
            lines.iter().map(|line| format!("{line}\n")).collect()
        };
        std::fs::write(dir.join("groups.jsonl"), text(&groups)).unwrap();
        std::fs::write(dir.join("attribution.jsonl"), text(&who)).unwrap();

        let sorting = Sorting::read(&dir, &PrivateList::default(), from).unwrap();
        let mut held: Vec<&str> = sorting.groups.keys().map(String::as_str).collect();
        held.sort();
        assert_eq!(held, ["in-the-hours", "long"]);
        assert_eq!(sorting.ended.len(), 1, "only the end within the hours");
        assert_eq!(
            sorting.who("long"),
            (LoadGroup::AgentHarnesses, "Pi".into())
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_lines_time_is_read_without_parsing_it() {
        assert_eq!(
            quick_t(r#"{"v":1,"group":"a","t":1797541085567,"x":2}"#),
            Some(1797541085567)
        );
        assert_eq!(quick_t(r#"{"v":1}"#), None);
    }
}
