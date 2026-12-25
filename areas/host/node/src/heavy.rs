//! `heavy_show`: how heavy's and Host's jobs have fared, from Host's
//! records. Their claims (`claims.jsonl`) give when each job asked for room
//! and when it was given it; the meter's groups (`groups.jsonl`) give each
//! job's scope starting and ending, and how it ended. systemd tells no
//! command's exit from a scope, so that of a job of Host's is from its claim.
//!
//! The files only grow, so each is read once: an answer reads on from
//! where the last one stopped, and the first starts a little over a week
//! back, found by halving the file on its lines' times rather than reading
//! what came before. What is kept between answers is counts' worth: for
//! each claim still waiting its time, process and boot, for each job
//! running its group, for each given room when and how long it waited,
//! and for each that ended when and how. Nothing that names a job is kept
//! or given.
//!
//! A file replaced or cut short and grown again is told by its first
//! line, kept and compared on each read, and read afresh.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read as _, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ahjo_core::Error;
use ahjo_host_contract::{
    UNAVAILABLE,
    claims::{AskedOf, ClaimEvent, ClaimLine, EndedBy},
    heavy::{HEAVY_BACK, HeavyEnd, HeavyHour, HeavyShown, HeavyTally},
    record::{GroupEnding, GroupEvent},
};

use crate::meter::{host_unit, is_job};

/// How much further back than the week the first read starts: a claim
/// asked before the week and given room in it, a job started before it
/// and ending in it, and lines a little out of order.
const MARGIN: u64 = 24 * 3_600_000;
const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
/// How much later than its claim an asker's process may seem to have
/// started and still be taken for the asker. `btime` follows the wall
/// clock, and on WSL the clock steps forward after the host sleeps, so a
/// process's start read through it can land minutes late; a pid reused
/// within these minutes of a claim is taken for its asker.
pub(crate) const START_SLACK: u64 = 5 * 60_000;

/// The records' reader, kept for the node's life.
pub struct Heavy {
    pub records: Option<PathBuf>,
    /// Where the process table is (`/proc`): which boot this is and which
    /// asking processes still run.
    pub proc: PathBuf,
    /// The process table's clock ticks a second, for a process's start.
    pub ticks: u64,
    kept: Mutex<Kept>,
}

impl Heavy {
    pub fn new(records: Option<PathBuf>, proc: PathBuf) -> Heavy {
        Heavy {
            records,
            proc,
            ticks: clock_ticks(),
            kept: Mutex::default(),
        }
    }

    /// The answer at `now`, read on from the last. It reads files and
    /// blocks: call it off the async threads.
    pub fn show(&self, node: String, now: u64) -> Result<HeavyShown, Error> {
        let Some(dir) = &self.records else {
            return Err(Error::new(
                UNAVAILABLE,
                "This node keeps no records: set [host] records to a folder for its meter",
            ));
        };
        let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        let from = now.saturating_sub(HEAVY_BACK + MARGIN);
        let mut not_read = Vec::new();
        let claims = dir.join("claims.jsonl");
        if let Err(e) = kept.read_claims(&claims, from) {
            not_read.push(format!("claims.jsonl: {e}"));
        }
        if let Err(e) = kept.read_groups(&dir.join("groups.jsonl"), from) {
            not_read.push(format!("groups.jsonl: {e}"));
        }
        kept.forget_before(from);
        not_read.extend(unread_claims(kept.unread.len()));
        let boot = std::fs::read_to_string(self.proc.join("sys/kernel/random/boot_id"))
            .map(|b| b.trim().to_owned())
            .ok();
        let booted = std::fs::read_to_string(self.proc.join("stat"))
            .ok()
            .and_then(|stat| boot_time(&stat));
        // The asker still runs when its process started no later than it
        // asked: a process started after is another given the same pid.
        // The pids are the askers' as the node sees them: all run in the
        // host's pid namespace. A start can read late by a clock step
        // ([`START_SLACK`]); with no boot time or no process, the claim
        // is not taken as waiting.
        let alive = |pid: u32, asked: u64| {
            let Some(booted) = booted else { return false };
            std::fs::read_to_string(self.proc.join(format!("{pid}/stat")))
                .ok()
                .and_then(|stat| start_ticks(&stat))
                .is_some_and(|ticks| booted + ticks * 1000 / self.ticks <= asked + START_SLACK)
        };
        Ok(kept.answer(node, now, boot.as_deref(), alive, not_read))
    }
}

/// The process table's clock ticks a second.
pub(crate) fn clock_ticks() -> u64 {
    // SAFETY: it only reads.
    match unsafe { libc::sysconf(libc::_SC_CLK_TCK) } {
        t if t > 0 => t as u64,
        _ => 100,
    }
}

/// When the machine booted, Unix ms, from `/proc/stat`'s `btime`.
pub(crate) fn boot_time(stat: &str) -> Option<u64> {
    let secs: u64 = stat
        .lines()
        .find_map(|line| line.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()?;
    Some(secs * 1000)
}

/// A process's start in clock ticks after boot: `/proc/<pid>/stat`'s 22nd
/// field, counted after the name, which may hold spaces and parentheses.
pub(crate) fn start_ticks(stat: &str) -> Option<u64> {
    let after_name = &stat[stat.rfind(')')? + 1..];
    after_name.split_whitespace().nth(19)?.parse().ok()
}

/// One file read on from where it was left.
#[derive(Default)]
pub(crate) struct Tail {
    /// The file's identity (device, inode), to tell a new file from the
    /// one read.
    id: Option<(u64, u64)>,
    offset: u64,
    /// Its first line as read, to tell a file replaced or cut short and
    /// grown again from the one read.
    head: Option<String>,
    /// Its first line's time: the oldest it holds.
    began: Option<u64>,
}

impl Tail {
    /// The time of the file's first line, once read.
    pub(crate) fn began(&self) -> Option<u64> {
        self.began
    }

    /// The whole lines added since the last call that `keep` wants, and
    /// whether the file was read afresh: one that is new, shorter than was
    /// read or begins with another line is read again from the first line
    /// at or after `from`.
    pub(crate) fn read(
        &mut self,
        file: &Path,
        from: u64,
        mut keep: impl FnMut(&str) -> bool,
    ) -> std::io::Result<(bool, Vec<String>)> {
        use std::os::unix::fs::MetadataExt;
        let mut f = std::fs::File::open(file)?;
        let meta = f.metadata()?;
        let id = Some((meta.dev(), meta.ino()));
        let head = first_line(&mut f)?;
        let fresh = id != self.id || meta.len() < self.offset || head != self.head;
        if fresh {
            *self = Tail {
                id,
                offset: start_at(&mut f, meta.len(), from)?,
                began: head.as_deref().and_then(at_of),
                head,
            };
        }
        f.seek(SeekFrom::Start(self.offset))?;
        let mut reader = BufReader::new(f);
        let mut line = Vec::new();
        let mut kept = Vec::new();
        loop {
            line.clear();
            let n = reader.read_until(b'\n', &mut line)?;
            // A line still being written is left for the next read.
            if n == 0 || line.last() != Some(&b'\n') {
                break;
            }
            self.offset += n as u64;
            // A line cut within a character is still a line to count.
            let text = String::from_utf8_lossy(&line);
            if keep(text.trim_end()) {
                kept.push(text.trim_end().to_owned());
            }
        }
        Ok((fresh, kept))
    }
}

/// The file's first line.
fn first_line(f: &mut std::fs::File) -> std::io::Result<Option<String>> {
    f.seek(SeekFrom::Start(0))?;
    let mut line = String::new();
    BufReader::new(f.take(64 * 1024)).read_line(&mut line)?;
    Ok((!line.is_empty()).then_some(line))
}

/// Where in a file of `len` bytes, its lines in time order, the lines at
/// or after `from` begin, found by halving: the start of a line at most a
/// stretch before the first of them.
fn start_at(f: &mut std::fs::File, len: u64, from: u64) -> std::io::Result<u64> {
    const STRETCH: u64 = 64 * 1024;
    // The start of the first whole line after `at`, and the time of the
    // first line from there that has one: a garbled line, or one with no
    // time, is stepped over rather than read as old.
    let mut line_after = |at: u64| -> std::io::Result<(u64, Option<u64>)> {
        f.seek(SeekFrom::Start(at))?;
        let mut reader = BufReader::new(&mut *f);
        let mut line = Vec::new();
        let skip = match at {
            0 => 0,
            _ => reader.read_until(b'\n', &mut line)? as u64,
        };
        loop {
            line.clear();
            if reader.read_until(b'\n', &mut line)? == 0 {
                return Ok((at + skip, None));
            }
            if let Some(time) = std::str::from_utf8(&line).ok().and_then(at_of) {
                return Ok((at + skip, Some(time)));
            }
        }
    };
    let (mut lo, mut hi) = (0, len);
    while hi - lo > STRETCH {
        let mid = lo + (hi - lo) / 2;
        match line_after(mid)? {
            (_, Some(at)) if at >= from => hi = mid,
            // An older line, or none with a time to the end: on from it.
            _ => lo = mid,
        }
    }
    Ok(line_after(lo)?.0)
}

/// A record line's `at`, read without parsing it, as
/// [`crate::events`]'s reader does: a key's quotes are never escaped.
pub(crate) fn at_of(line: &str) -> Option<u64> {
    let rest = &line[line.find("\"at\":")? + 5..];
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// A record line's string field `key`, read without parsing it: for ids.
pub(crate) fn text_of<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let pattern = format!("\"{key}\":\"");
    let rest = &line[line.find(&pattern)? + pattern.len()..];
    rest.split('"').next()
}

/// What a reader says of `lines` lines of `claims.jsonl` it could not
/// read: cut short, or written by a tool newer than this node.
pub(crate) fn unread_claims(lines: usize) -> Option<String> {
    match lines {
        0 => None,
        1 => Some("claims.jsonl: 1 line could not be read".into()),
        n => Some(format!("claims.jsonl: {n} lines could not be read")),
    }
}

/// A claim asked and not answered yet.
struct Asking {
    at: u64,
    pid: u32,
    boot: String,
}

/// What the reads have found, counts' worth.
#[derive(Default)]
struct Kept {
    claims: Tail,
    groups: Tail,
    asking: HashMap<String, Asking>,
    /// When each job was given room and how long it had waited.
    given: Vec<(u64, u64)>,
    /// Each heavy job running, by its group, with its unit.
    running: HashMap<String, String>,
    /// Jobs that ended while the meter was down, by the start that found
    /// them gone, whose end the meter writes once it has asked the
    /// journal: counted when it comes, not running meanwhile.
    gone: HashMap<String, (u64, String)>,
    /// When each job ended, how, and its unit.
    ended: Vec<(u64, HeavyEnd, String)>,
    /// The jobs of Host's whose command exited with other than 0, by unit,
    /// and when: a job's claim and its group end in either order.
    exited_badly: HashMap<String, u64>,
    /// The claims' lines that could not be read, each by its time, or by
    /// that of the line before it when it has none.
    unread: Vec<u64>,
}

impl Kept {
    fn read_claims(&mut self, file: &Path, from: u64) -> std::io::Result<()> {
        // Waits, changes and ends but Host's tell nothing here, so they are
        // not parsed unless they are cut short.
        let (fresh, lines) = self.claims.read(file, from, |line| {
            let is_passed_over = ["waited", "changed", "released"]
                .iter()
                .any(|event| line.contains(&format!("\"event\":\"{event}\"")));
            let is_hosts_end = line.contains("\"ended_by\":\"self\"");
            !line.is_empty() && !(is_passed_over && !is_hosts_end && line.ends_with('}'))
        })?;
        if fresh {
            self.exited_badly.clear();
            self.asking.clear();
            self.given.clear();
            self.unread.clear();
        }
        let mut last = from;
        for line in lines {
            last = at_of(&line).unwrap_or(last);
            let Ok(claim) = serde_json::from_str::<ClaimLine>(&line) else {
                self.unread.push(last);
                continue;
            };
            match claim.event {
                ClaimEvent::Asked(a) if matches!(a.by, AskedOf::Heavy | AskedOf::Host) => {
                    self.asking.insert(
                        claim.claim,
                        Asking {
                            at: claim.at,
                            pid: a.pid,
                            boot: claim.boot_id,
                        },
                    );
                }
                ClaimEvent::Granted { .. } => {
                    if let Some(ask) = self.asking.remove(&claim.claim) {
                        self.given.push((claim.at, claim.at.saturating_sub(ask.at)));
                    }
                }
                ClaimEvent::Refused { .. } => {
                    self.asking.remove(&claim.claim);
                }
                ClaimEvent::Released {
                    exit: Some(exit),
                    ended_by: Some(EndedBy::Itself),
                    ..
                } if exit != 0 => {
                    self.exited_badly.insert(host_unit(&claim.claim), claim.at);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn read_groups(&mut self, file: &Path, from: u64) -> std::io::Result<()> {
        // A heavy job's start, the end of one that started (kept or among
        // these lines), and the meter's starts, which say what still runs.
        let (running, gone) = (&self.running, &self.gone);
        let mut started: std::collections::HashSet<String> = Default::default();
        let (fresh, lines) = self.groups.read(file, from, |line| {
            if line.contains("\"event\":\"started\"") {
                return true;
            }
            if line.contains("\"appeared\"") && text_of(line, "path").is_some_and(is_job) {
                if let Some(group) = text_of(line, "group") {
                    started.insert(group.to_owned());
                }
                return true;
            }
            line.contains("\"ended\"")
                && text_of(line, "group").is_some_and(|g| {
                    running.contains_key(g) || gone.contains_key(g) || started.contains(g)
                })
        })?;
        if fresh {
            self.running.clear();
            self.gone.clear();
            self.ended.clear();
        }
        for line in lines {
            match serde_json::from_str::<GroupEvent>(&line) {
                Ok(GroupEvent::Appeared(a)) if is_job(&a.path) => {
                    self.running.insert(a.group, a.unit);
                }
                // The meter started again: what it does not go on with
                // ended in the gap, so an end it never wrote cannot leave a
                // job running for good.
                Ok(GroupEvent::Started(s)) => {
                    let (on, gone): (HashMap<_, _>, HashMap<_, _>) = self
                        .running
                        .drain()
                        .partition(|(g, _)| s.continuing.iter().any(|open| open.group == *g));
                    self.running = on;
                    self.gone
                        .extend(gone.into_iter().map(|(g, unit)| (g, (s.at, unit))));
                }
                Ok(GroupEvent::Ended(e)) => {
                    let gone = self.gone.remove(&e.group).map(|(_, unit)| unit);
                    if let Some(unit) = self.running.remove(&e.group).or(gone) {
                        let end = e.ending.value().map_or(HeavyEnd::NotRead, end_of);
                        self.ended.push((e.at.unwrap_or(e.noticed_at), end, unit));
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Lets go of what is older than `from`, so what is kept stays a
    /// week's.
    fn forget_before(&mut self, from: u64) {
        self.asking.retain(|_, a| a.at >= from);
        self.unread.retain(|at| *at >= from);
        self.gone.retain(|_, (at, _)| *at >= from);
        self.exited_badly.retain(|_, at| *at >= from);
        self.given.retain(|(at, _)| *at >= from);
        self.ended.retain(|(at, ..)| *at >= from);
    }

    fn answer(
        &self,
        node: String,
        now: u64,
        boot: Option<&str>,
        alive: impl Fn(u32, u64) -> bool,
        mut not_read: Vec<String>,
    ) -> HeavyShown {
        // Only a claim of this boot whose asker still runs waits: one
        // with nothing after its asking may have gone without a word.
        let waiting: Vec<u64> = self
            .asking
            .values()
            .filter(|a| Some(a.boot.as_str()) == boot && alive(a.pid, a.at))
            .map(|a| a.at)
            .collect();
        // Each span's ends, and the longest wait of those given room in
        // it.
        let tally = |from: u64, until: u64| {
            let mut t = HeavyTally::default();
            for (_, end, unit) in self
                .ended
                .iter()
                .filter(|(at, ..)| from <= *at && *at < until)
            {
                match end {
                    HeavyEnd::Done | HeavyEnd::NotRead if self.exited_badly.contains_key(unit) => {
                        t.failed += 1
                    }
                    HeavyEnd::Done => t.done += 1,
                    HeavyEnd::Failed => t.failed += 1,
                    HeavyEnd::StoppedForMemory => t.stopped_for_memory += 1,
                    HeavyEnd::NotRead => t.end_not_read += 1,
                }
            }
            t.longest_wait_ms = self
                .given
                .iter()
                .filter(|(at, _)| from <= *at && *at < until)
                .map(|(_, wait)| *wait)
                .max();
            t
        };
        let week = now.saturating_sub(HEAVY_BACK);
        let until = now + 1;
        let mut starts: Vec<u64> = self
            .ended
            .iter()
            .map(|(at, ..)| *at)
            .chain(self.given.iter().map(|(at, _)| *at))
            .filter(|at| week <= *at && *at < until)
            .map(|at| at / HOUR * HOUR)
            .collect();
        starts.sort_unstable();
        starts.dedup();
        let hours = starts
            .into_iter()
            .map(|hour| HeavyHour {
                hour,
                tally: tally(hour.max(week), (hour + HOUR).min(until)),
            })
            .collect();
        let week_tally = tally(week, until);
        match week_tally.end_not_read {
            0 => {}
            1 => not_read.push("1 job's end this week could not be read".into()),
            n => not_read.push(format!("{n} jobs' ends this week could not be read")),
        }
        HeavyShown {
            node,
            now,
            waiting: waiting.len() as u32,
            waiting_longest_ms: waiting.iter().min().map(|at| now.saturating_sub(*at)),
            running: self.running.len() as u32,
            day: tally(now.saturating_sub(DAY), until),
            week: week_tally,
            hours,
            waits_from: self.claims.began.filter(|at| *at > week),
            ends_from: self.groups.began.filter(|at| *at > week),
            not_read: (!not_read.is_empty()).then(|| not_read.join("; ")),
        }
    }
}

/// How a job ended: stopped for memory where a process in it was killed
/// for memory, failed where systemd read its end as a failure and it was
/// not asked to stop, and otherwise done.
/// An ending with no result is done too: the journal held no line on the
/// end, which is how a clean end that used little reads (see
/// `meter::journal`).
pub(crate) fn end_of(end: &GroupEnding) -> HeavyEnd {
    let for_memory = end.kernel_oom_kills > 0
        || end.oomd_killed.is_some_and(|n| n > 0)
        || end.result.as_deref() == Some("oom-kill");
    let failed = !end.stopped && end.result.as_deref().is_some_and(|r| r != "success");
    match (for_memory, failed) {
        (true, _) => HeavyEnd::StoppedForMemory,
        (false, true) => HeavyEnd::Failed,
        (false, false) => HeavyEnd::Done,
    }
}
