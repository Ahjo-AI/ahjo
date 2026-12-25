//! Each node's host as its host channel tells it, and what the page makes
//! of it: the figures each row reads, what is wrong now, and the words a
//! reading is written and handed over in. Plain data; the page draws it.

use ahjo_app_kit::hub::now_ms;
pub use ahjo_host_contract::{Disk, Event, Heavy, Point, Reading, State, Usage};
use ahjo_host_contract::{
    EventFrame, HOST_EVENT as EVENT, HOST_READING as READING, HOST_STATE as STATE, MINUTE, Minute,
    ReadingFrame,
};
use std::collections::{BTreeMap, HashMap};

/// Events the app keeps per node: the node keeps more.
pub const EVENTS_KEPT: usize = 50;
/// An hour, in ms: how far back a row's small line reaches.
pub const HOUR: u64 = 3_600_000;
/// A day: how far back the history reaches.
pub const DAY: u64 = 24 * HOUR;

/// One node's host: the state as the channel opened, the minute filling
/// since, and the minutes closed since.
#[derive(Default)]
pub struct NodeHost {
    pub state: State,
    /// When the machine started, Unix ms, as its readings tell it.
    pub started: Option<u64>,
    /// When its latest reading came, by this app's clock: a node's own may
    /// be off. The one a state brings may be a minute old already, or older
    /// where the node stopped reading; the state does not say.
    pub came: u64,
    open: Option<Minute>,
}

/// What every node's host channel said last. A node that goes away keeps
/// its figures, so the page shows what it last knew.
#[derive(Default)]
pub struct Hosts {
    pub nodes: HashMap<String, NodeHost>,
    errors: HashMap<String, BTreeMap<u8, String>>,
}

impl Hosts {
    /// Takes a host frame from `node`, giving back a new event, which the
    /// status line tells. `None` if the frame was not Host's.
    pub fn take(&mut self, node: &str, kind: u8, body: &[u8]) -> Option<Option<Event>> {
        if !matches!(kind, EVENT | STATE | READING) {
            return None;
        }
        match self.read(node, kind, body) {
            Ok(event) => {
                if let Some(errors) = self.errors.get_mut(node) {
                    errors.remove(&kind);
                }
                Some(event)
            }
            Err(error) => {
                log::warn!("Host frame {kind:#04x} from {node} did not read: {error}");
                self.errors.entry(node.into()).or_default().insert(
                    kind,
                    format!(
                        "The node sent host data this app cannot read: {error}. Update the app."
                    ),
                );
                Some(None)
            }
        }
    }

    pub fn frame_errors(&self, node: &str) -> impl Iterator<Item = &String> {
        self.errors.get(node).into_iter().flat_map(BTreeMap::values)
    }

    /// Whether what the machine reads now cannot be read. An event that
    /// did not read says nothing of the figures.
    pub fn figures_unread(&self, node: &str) -> bool {
        (self.errors.get(node)).is_some_and(|e| e.contains_key(&STATE) || e.contains_key(&READING))
    }

    fn read(&mut self, node: &str, kind: u8, body: &[u8]) -> serde_json::Result<Option<Event>> {
        match kind {
            EVENT => {
                let e = serde_json::from_slice::<EventFrame>(body)?.event;
                if let Some(n) = self.nodes.get_mut(node) {
                    n.state.events.push(e.clone());
                    let over = n.state.events.len().saturating_sub(EVENTS_KEPT);
                    n.state.events.drain(..over);
                }
                Ok(Some(e))
            }
            STATE => {
                let mut s = serde_json::from_slice::<State>(body)?;
                let over = s.events.len().saturating_sub(EVENTS_KEPT);
                s.events.drain(..over);
                // Its reading was taken up to a minute ago, so it does not
                // tell the start; the next one does, at once while watched.
                let started = self.nodes.get(node).and_then(|n| n.started);
                self.nodes.insert(
                    node.to_string(),
                    NodeHost {
                        started,
                        came: now_ms(),
                        state: s,
                        open: None,
                    },
                );
                Ok(None)
            }
            READING => {
                let r = serde_json::from_slice::<ReadingFrame>(body)?;
                if let Some(n) = self.nodes.get_mut(node) {
                    n.add(r, now_ms());
                }
                Ok(None)
            }
            _ => unreachable!("only Host frame kinds reach this store"),
        }
    }
}

/// When the machine started, by a reading that `came` then. Whole seconds
/// and a slow way here only ever make the start look later, so the earliest
/// told stands, until one is later by more than any delay: a restart.
fn started(r: &Reading, came: u64, known: Option<u64>) -> Option<u64> {
    let Some(up) = r.uptime else {
        return known;
    };
    let told = came.saturating_sub(up * 1000);
    known
        .filter(|k| (*k..*k + MINUTE).contains(&told))
        .or(Some(told))
}

impl NodeHost {
    /// A reading joins its minute, as the node's history does: the last
    /// minute the state brought, if it is still this one, or a new one.
    fn add(&mut self, r: ReadingFrame, came: u64) {
        let minutes = &mut self.state.minutes;
        let open = match self.open.take() {
            Some(m) if m.holds(r.point.at) => Some(m),
            Some(m) => {
                if let Some(last) = minutes.last_mut()
                    && m.holds(last.at)
                {
                    *last = m.point();
                }
                None
            }
            None => None,
        };
        let mut minute = open.unwrap_or_else(|| {
            let mut m = Minute::starting(r.point.at);
            // The state's last minute was still filling: start from it.
            if let Some(last) = minutes.last()
                && m.holds(last.at)
            {
                m.add(last);
            }
            m
        });
        minute.add(&r.point);
        match minutes.last_mut() {
            Some(last) if minute.holds(last.at) => *last = minute.point(),
            _ => minutes.push(minute.point()),
        }
        let end = r.point.at;
        minutes.retain(|p| p.at + DAY + MINUTE > end);
        self.open = Some(minute);
        self.started = started(&r.reading, came, self.started);
        self.came = came;
        self.state.latest = Some(r.reading);
    }
}

/// What a row of the page reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Figure {
    Cpu,
    Memory,
    Swap,
    Gpu,
    Vram,
    /// The reading's disk at this place.
    Disk(usize),
}

impl Figure {
    pub fn of(self, p: &Point) -> Option<f32> {
        match self {
            Figure::Cpu => p.cpu,
            Figure::Memory => p.memory,
            Figure::Swap => p.swap,
            Figure::Gpu => p.gpu,
            Figure::Vram => p.vram,
            Figure::Disk(i) => p.disks.get(i).copied().flatten(),
        }
    }

    /// Its name, as a row says it.
    pub fn name(self, r: Option<&Reading>) -> String {
        match self {
            Figure::Cpu => "CPU".into(),
            Figure::Memory => "Memory".into(),
            Figure::Swap => "Swap".into(),
            Figure::Gpu => "GPU".into(),
            Figure::Vram => "GPU memory".into(),
            Figure::Disk(i) => {
                let name = r
                    .and_then(|r| r.disks.get(i))
                    .map_or("", |d| d.name.as_str());
                format!("Disk {name}")
            }
        }
    }

    /// Its value now, in percent.
    pub fn now(self, r: &Reading) -> Option<f32> {
        match self {
            Figure::Cpu => r.cpu,
            Figure::Memory => r.memory.and_then(Usage::percent),
            Figure::Swap => r.swap.and_then(Usage::percent),
            Figure::Gpu => r.gpus.first().and_then(|g| g.util),
            Figure::Vram => r.gpus.first().and_then(|g| g.memory?.percent()),
            Figure::Disk(i) => r.disks.get(i).and_then(|d| d.usage().percent()),
        }
    }

    /// What it fills, in bytes, as the reading has it now.
    pub fn whole(self, r: &Reading) -> Option<Usage> {
        match self {
            Figure::Memory => r.memory,
            Figure::Swap => r.swap,
            Figure::Vram => r.gpus.first().and_then(|g| g.memory),
            Figure::Disk(i) => r.disks.get(i).map(Disk::usage),
            Figure::Cpu | Figure::Gpu => None,
        }
        .filter(|u| u.total > 0)
    }
}

/// The rows a node's host has: the GPU's only where a GPU is or was read.
pub fn figures(r: Option<&Reading>) -> Vec<Figure> {
    let mut out = bands(r);
    let disks = r.map_or(0, |r| r.disks.len());
    out.extend((0..disks).map(Figure::Disk));
    out
}

/// The figures drawn over time, as bands on one axis: CPU and memory, swap
/// where there is any, the GPU's only where a GPU is or was read. Disks
/// change by the day and stand apart as bars.
pub fn bands(r: Option<&Reading>) -> Vec<Figure> {
    let mut out = vec![Figure::Cpu, Figure::Memory];
    if r.is_some_and(|r| r.swap.is_some_and(|s| s.total > 0)) {
        out.push(Figure::Swap);
    }
    let gpu = r.is_some_and(|r| {
        !r.gpus.is_empty()
            || r.gpu_reason
                .as_deref()
                .is_some_and(|why| !why.contains("not found"))
    });
    if gpu {
        out.extend([Figure::Gpu, Figure::Vram]);
    }
    out
}

/// The figure's points from `start` on, as (at, value).
pub fn line(minutes: &[Point], figure: Figure, start: u64) -> Vec<(u64, f32)> {
    minutes
        .iter()
        .filter(|p| p.at >= start)
        .filter_map(|p| Some((p.at, figure.of(p)?)))
        .collect()
}

/// When a figure needs the user: memory nearly full, a disk nearly
/// full or nearly out of room, the GPU's memory full or the card hot.
const FULL_MEMORY: f32 = 90.;
const FULL_DISK: f32 = 90.;
const LOW_DISK: u64 = 10 << 30;
const FULL_VRAM: f32 = 95.;
const HOT_GPU: f32 = 85.;
/// Swapping this fast means memory is short.
const SWAPPING: f32 = 1024. * 1024.;

/// Something wrong with the host now, and the row that shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Trouble {
    pub figure: Option<Figure>,
    /// It happened earlier today rather than being so now: a process
    /// killed for want of memory.
    pub past: bool,
    pub text: String,
}

/// What is wrong with the host now, most pressing first. Empty when all is
/// well. `now` is Unix ms, for how recent an out-of-memory kill was.
pub fn troubles(s: &State, now: u64) -> Vec<Trouble> {
    let mut out = vec![];
    let Some(r) = s.latest.as_ref() else {
        return out;
    };
    if let Some(m) = r.memory
        && m.percent().is_some_and(|p| p >= FULL_MEMORY)
    {
        out.push(Trouble {
            figure: Some(Figure::Memory),
            past: false,
            text: format!("Memory {} full: {}", percent(m.percent()), of(m)),
        });
    }
    if let Some(bps) = r.swap_activity_bps
        && bps >= SWAPPING
    {
        out.push(Trouble {
            figure: Some(Figure::Memory),
            past: false,
            text: format!("Swapping {}/s: memory is short", bytes(bps as u64)),
        });
    }
    for e in s.events.iter().rev() {
        if e.kind == "host" && e.failure && e.at + DAY > now {
            out.push(Trouble {
                figure: Some(Figure::Memory),
                past: true,
                text: format!("{} at {}", e.text, ahjo_app_kit::clock::hhmm(e.at)),
            });
            break;
        }
    }
    for (i, d) in r.disks.iter().enumerate() {
        let free = d.total.saturating_sub(d.used);
        let share = d.usage().percent();
        if share.is_some_and(|p| p >= FULL_DISK) || (d.total > 0 && free < LOW_DISK) {
            out.push(Trouble {
                figure: Some(Figure::Disk(i)),
                past: false,
                text: format!(
                    "Disk {} {} full: {} free",
                    d.name,
                    percent(share),
                    bytes(free)
                ),
            });
        }
    }
    if let Some(g) = r.gpus.first() {
        if let Some(m) = g.memory
            && m.percent().is_some_and(|p| p >= FULL_VRAM)
        {
            out.push(Trouble {
                figure: Some(Figure::Vram),
                past: false,
                text: format!("GPU memory {} full: {}", percent(m.percent()), of(m)),
            });
        }
        if let Some(c) = g.temp
            && c >= HOT_GPU
        {
            out.push(Trouble {
                figure: Some(Figure::Gpu),
                past: false,
                text: format!("GPU at {c:.0} °C"),
            });
        }
    }
    out
}

/// The day's last process killed for want of memory, in words. The host's
/// other failures, which may be newer, are not told.
pub fn last_kill(s: &State, now: u64) -> Option<String> {
    let kill = |e: &&Event| {
        e.kind == "host" && e.failure && e.at + DAY > now && e.text.starts_with("Out of memory")
    };
    let e = s.events.iter().rev().find(kill)?;
    Some(format!("{} at {}", e.text, ahjo_app_kit::clock::hhmm(e.at)))
}

/// Whether a figure is in trouble now.
pub fn warns(troubles: &[Trouble], figure: Figure) -> bool {
    troubles.iter().any(|t| !t.past && t.figure == Some(figure))
}

/// A percent: one decimal below 10, whole above, `--` when unknown.
pub fn percent(v: Option<f32>) -> String {
    match v {
        None => "--".into(),
        Some(v) => {
            let v = v.clamp(0., 100.);
            if v < 10. {
                format!("{v:.1}%")
            } else {
                format!("{v:.0}%")
            }
        }
    }
}

/// Bytes in 1024s, said as the load says them (`load_store::gb`): B, KB,
/// MB, GB, TB; one decimal below 10.
pub fn bytes(n: u64) -> String {
    if n == 0 {
        return "0 B".into();
    }
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024. && i < units.len() - 1 {
        v /= 1024.;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else if v < 10. {
        format!("{v:.1} {}", units[i])
    } else {
        format!("{v:.0} {}", units[i])
    }
}

/// `2.9 GB of 31 GB`.
pub fn of(u: Usage) -> String {
    format!("{} of {}", bytes(u.used), bytes(u.total))
}

/// An uptime as a clock counts it: `4d 06:12:08`, `06:12:08`.
pub fn ticker(secs: u64) -> String {
    let (d, h, m, s) = (
        secs / 86_400,
        secs % 86_400 / 3600,
        secs % 3600 / 60,
        secs % 60,
    );
    let clock = format!("{h:02}:{m:02}:{s:02}");
    if d > 0 {
        format!("{d}d {clock}")
    } else {
        clock
    }
}

/// `3d 4h`, `4h 12m`, `12m`.
pub fn uptime(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m}m")
    } else {
        format!("{m}m")
    }
}

/// A folder as a row has room for: home as `~`.
pub fn folder(cwd: &str, home: Option<&str>) -> String {
    match home {
        Some(h) if !h.is_empty() && cwd.starts_with(h) => format!("~{}", &cwd[h.len()..]),
        _ => cwd.to_owned(),
    }
}

/// Where a heavy program runs, as its line says it: the session working in
/// its folder, if one is (the deepest, but never one at `/` or home, which
/// would claim everything), then the folder.
pub fn place(cwd: Option<&str>, sessions: &[(&str, &str)], home: Option<&str>) -> String {
    let Some(cwd) = cwd else {
        return String::new();
    };
    let session = sessions
        .iter()
        .filter(|(_, at)| *at != "/" && Some(*at) != home)
        .filter(|(_, at)| {
            cwd == *at
                || cwd
                    .strip_prefix(at)
                    .is_some_and(|rest| rest.starts_with('/'))
        })
        .max_by_key(|(_, at)| at.len());
    let folder = folder(cwd, home);
    match session {
        Some((name, _)) => format!("{name} · {folder}"),
        None => folder,
    }
}

/// A heavy program as a line says it: `rustc ×12`.
pub fn program(h: &Heavy) -> String {
    match h.pids.len() {
        0 | 1 => h.name.clone(),
        n => format!("{} ×{n}", h.name),
    }
}

/// What one figure reads now, in words: `2.9 GB of 31 GB (9.4%)`.
pub fn reading_words(figure: Figure, r: &Reading) -> String {
    let p = percent(figure.now(r));
    match figure.whole(r) {
        Some(u) => format!("{} ({p})", of(u)),
        None => p,
    }
}

/// The line Send hands the host over with: where, what is wrong or that
/// all is well, every figure now and what is heaviest.
pub fn reference(device: &str, environment: &str, s: &State, now: u64) -> String {
    let Some(r) = s.latest.as_ref() else {
        return format!("host {device} ({environment}): no reading yet");
    };
    let troubles = troubles(s, now);
    let verdict = if troubles.is_empty() {
        "all right".to_owned()
    } else {
        troubles
            .iter()
            .map(|t| t.text.clone())
            .collect::<Vec<_>>()
            .join("; ")
    };
    let figures: Vec<String> = figures(Some(r))
        .into_iter()
        .map(|f| format!("{} {}", f.name(Some(r)), reading_words(f, r)))
        .collect();
    let mut out = format!(
        "host {device} ({environment}): {verdict}. {}",
        figures.join(", ")
    );
    if let Some(up) = r.uptime {
        out.push_str(&format!(", up {}", uptime(up)));
    }
    let heavy: Vec<String> = r
        .heavy
        .as_deref()
        .unwrap_or_default()
        .iter()
        .take(3)
        .map(heavy_words)
        .collect();
    if !heavy.is_empty() {
        out.push_str(&format!(". Heaviest: {}", heavy.join("; ")));
    }
    out
}

fn heavy_words(h: &Heavy) -> String {
    let mut out = program(h);
    if let Some(cwd) = &h.cwd {
        out.push_str(&format!(" in {cwd}"));
    }
    out.push_str(&format!(" {}", bytes(h.memory)));
    if let Some(cpu) = h.cpu {
        out.push_str(&format!(" {} CPU", percent(Some(cpu))));
    }
    out
}

/// A program is heavy from this share of the machine's CPU, or of its
/// memory, in percent.
const HEAVY_CPU: f32 = 10.;
const HEAVY_MEMORY: f32 = 10.;

/// The programs that weigh on the machine now, which the overview names;
/// none while it idles. (A figure's own page lists the heaviest whatever
/// they weigh.)
pub fn weighing(r: &Reading) -> Vec<Heavy> {
    let total = r.memory.map_or(0, |m| m.total);
    r.heavy
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter(|h| {
            h.cpu.is_some_and(|cpu| cpu >= HEAVY_CPU)
                || (total > 0 && h.memory as f32 / total as f32 * 100. >= HEAVY_MEMORY)
        })
        .cloned()
        .collect()
}

/// What is heavy, heaviest by `figure` first (memory unless CPU).
pub fn sorted(heavy: &[Heavy], figure: Figure) -> Vec<&Heavy> {
    let mut out: Vec<&Heavy> = heavy.iter().collect();
    if figure == Figure::Cpu {
        out.sort_by(|a, b| b.cpu.unwrap_or(0.).total_cmp(&a.cpu.unwrap_or(0.)));
    } else {
        out.sort_by_key(|h| std::cmp::Reverse(h.memory));
    }
    out
}

/// How much a disk's use changed since `start`: bytes (may be negative),
/// from its share then and its size now.
pub fn grew(s: &State, disk: usize, start: u64) -> Option<(i64, u64)> {
    let d = s.latest.as_ref()?.disks.get(disk)?;
    let (at, then) = line(&s.minutes, Figure::Disk(disk), start)
        .first()
        .copied()?;
    let before = (then as f64 / 100. * d.total as f64) as i64;
    Some((d.used as i64 - before, at))
}

/// A disk's change in words. The history keeps a tenth of a percent, so
/// less than that of the disk is no change it can tell.
pub fn change(grew: i64, total: u64) -> String {
    if grew.unsigned_abs() <= total / 1000 {
        return "unchanged".into();
    }
    let sign = if grew < 0 { "−" } else { "+" };
    format!("{sign}{}", bytes(grew.unsigned_abs()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_host_contract::Gpu;

    fn p(at: u64, cpu: f32) -> Point {
        Point {
            at,
            cpu: Some(cpu),
            ..Point::default()
        }
    }

    fn frame(at: u64, cpu: f32) -> Vec<u8> {
        let reading = Reading {
            at,
            cpu: Some(cpu),
            ..Reading::default()
        };
        serde_json::to_vec(&ReadingFrame {
            point: Point::of(&reading),
            reading,
        })
        .unwrap()
    }

    #[test]
    fn a_late_reading_does_not_move_the_start_and_a_restart_does() {
        let r = |up| Reading {
            uptime: Some(up),
            ..Reading::default()
        };
        let known = started(&r(100), 1_000_000, None);
        assert_eq!(known, Some(900_000));
        assert_eq!(started(&r(105), 1_012_000, known), known, "7 s late");
        assert_eq!(started(&r(104), 1_003_500, known), Some(899_500));
        assert_eq!(started(&r(5), 1_200_000, known), Some(1_195_000));
        assert_eq!(started(&Reading::default(), 1_200_000, known), known);
    }

    #[test]
    fn unreadable_frames_set_errors_until_the_same_feed_recovers() {
        let mut hosts = Hosts::default();
        for kind in [STATE, READING, EVENT] {
            assert_eq!(hosts.take("node", kind, b"{"), Some(None));
            assert!(
                hosts.errors["node"][&kind]
                    .starts_with("The node sent host data this app cannot read:")
            );
        }
        let state = serde_json::to_vec(&State::default()).unwrap();
        hosts.take("other", STATE, &state);
        assert_eq!(hosts.frame_errors("node").count(), 3);
        hosts.take("node", STATE, &state);
        assert_eq!(hosts.frame_errors("node").count(), 2);
        assert!(!hosts.errors["node"].contains_key(&STATE));
        assert!(hosts.figures_unread("node"), "a reading still is not read");
        hosts.errors.get_mut("node").unwrap().remove(&READING);
        assert_eq!(hosts.frame_errors("node").count(), 1, "the event's");
        assert!(!hosts.figures_unread("node"));
    }

    #[test]
    fn readings_fill_the_minute_the_state_left_open_then_the_next() {
        let mut h = Hosts::default();
        let state = State {
            minutes: vec![p(0, 1.), p(MINUTE, 10.)],
            ..State::default()
        };
        h.take("n", STATE, &serde_json::to_vec(&state).unwrap());
        h.take("n", READING, &frame(MINUTE + 30_000, 30.));
        let minutes = &h.nodes["n"].state.minutes;
        assert_eq!(minutes.len(), 2);
        assert_eq!(minutes[1].cpu, Some(20.), "the open minute and the reading");
        h.take("n", READING, &frame(2 * MINUTE + 1, 50.));
        h.take("n", READING, &frame(2 * MINUTE + 2, 70.));
        let n = &h.nodes["n"].state;
        assert_eq!(n.minutes.len(), 3);
        assert_eq!(n.minutes[1].cpu, Some(20.), "the closed minute stays");
        assert_eq!(n.minutes[2].cpu, Some(60.));
        assert_eq!(n.latest.as_ref().unwrap().cpu, Some(70.));
        assert!(h.take("n", 0x88, b"{}").is_none());
    }

    #[test]
    fn a_day_of_readings_keeps_a_day() {
        let mut h = Hosts::default();
        h.take("n", STATE, &serde_json::to_vec(&State::default()).unwrap());
        for i in 0..(26 * 60) {
            h.take("n", READING, &frame(i * MINUTE, 1.));
        }
        let minutes = &h.nodes["n"].state.minutes;
        assert_eq!(minutes.len(), 24 * 60 + 1);
    }

    #[test]
    fn events_come_with_the_state_and_one_by_one_and_stay_bounded() {
        let mut h = Hosts::default();
        let state = br#"{"facts":{},"minutes":[],"latest":null,
            "events":[{"at":1,"kind":"node","failure":false,"text":"Ahjo 0.0.1 started"}]}"#;
        assert_eq!(h.take("n", STATE, state), Some(None));
        for i in 0..EVENTS_KEPT {
            let e = format!(
                r#"{{"event":{{"at":{},"kind":"peer","failure":true,"text":"rig went offline"}}}}"#,
                i + 2
            );
            let got = h.take("n", EVENT, e.as_bytes()).unwrap().unwrap();
            assert!(got.failure);
        }
        let events = &h.nodes["n"].state.events;
        assert_eq!(events.len(), EVENTS_KEPT);
        assert!(events.iter().all(|e| e.kind == "peer"), "the oldest went");
    }

    fn disk(name: &str, used: u64, total: u64) -> Disk {
        Disk {
            name: name.into(),
            mount: name.into(),
            used,
            total,
        }
    }

    #[test]
    fn all_is_well_says_nothing_and_each_trouble_names_its_row() {
        let gib = 1u64 << 30;
        let mut s = State {
            latest: Some(Reading {
                memory: Some(Usage {
                    used: 4 * gib,
                    total: 32 * gib,
                }),
                disks: vec![
                    disk("/", 400 * gib, 800 * gib),
                    disk("C:", 1900 * gib, 1905 * gib),
                ],
                gpus: vec![Gpu {
                    memory: Some(Usage { used: 2, total: 16 }),
                    temp: Some(40.),
                    ..Gpu::default()
                }],
                ..Reading::default()
            }),
            ..State::default()
        };
        let t = troubles(&s, 0);
        assert_eq!(t.len(), 1, "{t:?}");
        assert_eq!(t[0].figure, Some(Figure::Disk(1)));
        assert_eq!(t[0].text, "Disk C: 100% full: 5.0 GB free");
        s.latest.as_mut().unwrap().disks.pop();
        assert!(troubles(&s, 0).is_empty());

        let r = s.latest.as_mut().unwrap();
        r.memory = Some(Usage {
            used: 30 * gib,
            total: 32 * gib,
        });
        r.swap_activity_bps = Some(4. * 1024. * 1024.);
        s.events.push(Event {
            at: 5,
            kind: "host".into(),
            failure: true,
            text: "Out of memory: the kernel killed a process (1 since boot)".into(),
        });
        let t = troubles(&s, 10);
        assert_eq!(t.len(), 3, "{t:?}");
        assert!(t.iter().all(|t| t.figure == Some(Figure::Memory)));
        assert!(
            troubles(&s, 5 + DAY).len() == 2,
            "a day-old kill is history"
        );
    }

    #[test]
    fn rows_show_a_gpu_only_where_one_is_read() {
        let mut r = Reading {
            gpu_reason: Some("nvidia-smi not found".into()),
            disks: vec![disk("/", 1, 2)],
            ..Reading::default()
        };
        assert_eq!(
            figures(Some(&r)),
            [Figure::Cpu, Figure::Memory, Figure::Disk(0)]
        );
        r.gpu_reason = Some("nvidia-smi exit status: 9".into());
        assert!(
            figures(Some(&r)).contains(&Figure::Vram),
            "a GPU that failed"
        );
    }

    #[test]
    fn a_reading_is_handed_over_as_the_page_words_it() {
        let gib = 1u64 << 30;
        let s = State {
            latest: Some(Reading {
                cpu: Some(12.4),
                memory: Some(Usage {
                    used: 4 * gib,
                    total: 16 * gib,
                }),
                disks: vec![disk("/", 100 * gib, 400 * gib)],
                uptime: Some(3 * 86_400 + 4 * 3600),
                heavy: Some(vec![Heavy {
                    name: "rustc".into(),
                    cwd: Some("/srv/x".into()),
                    pids: vec![1, 2],
                    cpu: Some(40.),
                    memory: 2 * gib,
                }]),
                ..Reading::default()
            }),
            ..State::default()
        };
        assert_eq!(
            reference("rig", "wsl", &s, 0),
            "host rig (wsl): all right. CPU 12%, Memory 4.0 GB of 16 GB (25%), \
             Disk / 100 GB of 400 GB (25%), up 3d 4h. Heaviest: rustc ×2 in /srv/x 2.0 GB 40% CPU"
        );
        assert_eq!(
            reference("pad", "windows", &State::default(), 0),
            "host pad (windows): no reading yet"
        );
    }

    #[test]
    fn a_disk_says_how_much_it_grew() {
        let gib = 1u64 << 30;
        let s = State {
            minutes: vec![Point {
                at: 7,
                disks: vec![Some(50.)],
                ..Point::default()
            }],
            latest: Some(Reading {
                disks: vec![disk("/", 60 * gib, 100 * gib)],
                ..Reading::default()
            }),
            ..State::default()
        };
        assert_eq!(grew(&s, 0, 0), Some(((10 * gib) as i64, 7)));
        assert_eq!(grew(&s, 1, 0), None);
        let tb = 1u64 << 40;
        assert_eq!(change(-(129 << 20), 2 * tb), "unchanged", "within rounding");
        assert_eq!(change(40 << 30, 2 * tb), "+40 GB");
        assert_eq!(change(-(5 << 30), 2 * tb), "−5.0 GB");
    }

    #[test]
    fn writes_figures_plainly() {
        assert_eq!(percent(Some(4.25)), "4.2%");
        assert_eq!(percent(Some(30.4)), "30%");
        assert_eq!(percent(None), "--");
        assert_eq!(bytes(512), "512 B");
        assert_eq!(bytes(184_000_000), "175 MB");
        assert_eq!(bytes(1 << 30), "1.0 GB");
        assert_eq!(bytes(280 * 1024u64.pow(3)), "280 GB");
        assert_eq!(uptime(4 * 3600 + 12 * 60), "4h 12m");
        assert_eq!(folder("/home/me/x", Some("/home/me")), "~/x");
        assert_eq!(folder("/srv/x", Some("/home/me")), "/srv/x");
    }

    #[test]
    fn only_what_weighs_on_the_machine_is_heavy_now() {
        let program = |name: &str, cpu: f32, memory: u64| Heavy {
            name: name.into(),
            cpu: Some(cpu),
            memory,
            ..Heavy::default()
        };
        let mut r = Reading {
            memory: Some(Usage {
                used: 8 << 30,
                total: 32 << 30,
            }),
            heavy: Some(vec![
                program("idle", 0.4, 300 << 20),
                program("shell", 0., 20 << 20),
            ]),
            ..Reading::default()
        };
        assert!(weighing(&r).is_empty(), "an idle machine names nothing");
        r.heavy.as_mut().unwrap().extend([
            program("rustc", 35., 1 << 30),
            program("model", 1., 6 << 30),
        ]);
        let names: Vec<String> = weighing(&r).into_iter().map(|h| h.name).collect();
        assert_eq!(names, ["rustc", "model"]);
    }

    #[test]
    fn a_heavy_program_is_placed_in_the_session_working_in_its_folder() {
        let home = Some("/home/me");
        let sessions = [
            ("shell", "/home/me"),
            ("root", "/"),
            ("ahjo", "/srv/ahjo"),
            ("ui", "/srv/ahjo/ui"),
        ];
        let at = |cwd| place(Some(cwd), &sessions, home);
        assert_eq!(at("/srv/ahjo/ui/src"), "ui · /srv/ahjo/ui/src");
        assert_eq!(at("/srv/ahjo"), "ahjo · /srv/ahjo");
        assert_eq!(at("/srv/ahjo-next"), "/srv/ahjo-next", "not a prefix");
        assert_eq!(at("/home/me/x"), "~/x", "home claims nothing");
        assert_eq!(place(None, &sessions, home), "");
    }
}
