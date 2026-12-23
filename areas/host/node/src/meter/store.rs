//! The records folder: append-only JSON lines, one writer at a time.
//!
//! The folder is the user's alone (0700, files 0600). A lock file keeps a
//! second node (an upgrade's new one, briefly beside the old) from writing
//! at the same time. Day files are named by UTC date; a day that has
//! ended is compressed to `.jsonl.gz` and the plain file removed.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};

use ahjo_host_contract::record::{
    GroupAttribution, GroupEvent, GroupSample, HourLoad, MachineSample, OpenGroup,
};
use serde::Serialize;

const GROUPS: &str = "groups.jsonl";
const ATTRIBUTION: &str = "attribution.jsonl";
const SERIES: &str = "series";
const MACHINE: &str = "machine";

pub struct Store {
    dir: PathBuf,
    _lock: File,
    groups: File,
    attribution: File,
    hours: File,
    /// The last hour `hours.jsonl` holds at this version: it only grows.
    last_hour: Option<u64>,
    series: Option<(String, File)>,
    machine: Option<(String, File)>,
}

/// What the records held before this start.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Before {
    /// The groups open when the records stopped, by id.
    pub open: HashMap<String, OpenGroup>,
    /// The last moment written.
    pub last_at: Option<u64>,
}

/// Another process holds the records' lock.
pub fn is_held(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::WouldBlock
}

impl Store {
    /// Opens the records in `dir`, making it if needed. Fails with
    /// [`is_held`] while another process writes them.
    pub fn open(dir: &Path) -> io::Result<Store> {
        std::fs::create_dir_all(dir.join(SERIES))?;
        std::fs::create_dir_all(dir.join(MACHINE))?;
        for folder in [dir.to_owned(), dir.join(SERIES), dir.join(MACHINE)] {
            std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o700))?;
        }
        let lock = private(&dir.join("meter.lock"))?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Store {
            groups: appending(&dir.join(GROUPS))?,
            attribution: appending(&dir.join(ATTRIBUTION))?,
            hours: appending(&dir.join(super::hours::HOURS))?,
            last_hour: super::hours::summed(dir)?.into_iter().max(),
            dir: dir.to_owned(),
            _lock: lock,
            series: None,
            machine: None,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// What the records held before: the groups open at the last start
    /// and changed after it, and the last moment of the groups' record and
    /// of today's day files.
    pub fn before(&self, today: &str) -> io::Result<Before> {
        let mut before = since_last_start(&self.dir.join(GROUPS))?;
        for kind in [SERIES, MACHINE] {
            let file = self.dir.join(kind).join(format!("{today}.jsonl"));
            before.last_at = before.last_at.max(last_t(&file));
        }
        Ok(before)
    }

    pub fn group(&mut self, line: &GroupEvent) -> io::Result<()> {
        write_line(&mut self.groups, line)
    }

    pub fn attribution(&mut self, line: &GroupAttribution) -> io::Result<()> {
        write_line(&mut self.attribution, line)
    }

    /// The last hour written at this version.
    pub fn last_hour(&self) -> Option<u64> {
        self.last_hour
    }

    /// Appends an hour after the last; one at or before it is kept out
    /// (`false`), so `hours.jsonl` stays in time order. The hours between
    /// are the order's to work out first ([`super::order`]).
    pub fn hour(&mut self, line: &HourLoad) -> io::Result<bool> {
        if self.last_hour.is_some_and(|last| line.hour <= last) {
            return Ok(false);
        }
        write_line(&mut self.hours, line)?;
        self.last_hour = Some(line.hour);
        Ok(true)
    }

    pub fn sample(&mut self, line: &GroupSample) -> io::Result<()> {
        let file = day_file(&self.dir, SERIES, &mut self.series, line.t)?;
        write_line(file, line)
    }

    pub fn machine(&mut self, line: &MachineSample) -> io::Result<()> {
        let file = day_file(&self.dir, MACHINE, &mut self.machine, line.t)?;
        write_line(file, line)
    }
}

/// The UTC date of `t` (Unix milliseconds): `2026-12-11`.
pub fn day(t: u64) -> String {
    jiff::Timestamp::from_millisecond(t as i64)
        .map(|at| at.strftime("%Y-%m-%d").to_string())
        .unwrap_or_else(|_| "unknown".into())
}

/// `path` opened to add to, the user's alone even if it was made before
/// with a wider mode.
fn private(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    Ok(file)
}

/// `path` opened to add lines; a last line a crash cut short is ended, so
/// the next line starts on its own.
fn appending(path: &Path) -> io::Result<File> {
    let mut file = private(path)?;
    let length = file.metadata()?.len();
    if length > 0 {
        let mut last = [0u8];
        file.seek(SeekFrom::Start(length - 1))?;
        file.read_exact(&mut last)?;
        if last[0] != b'\n' {
            file.write_all(b"\n")?;
        }
    }
    Ok(file)
}

fn write_line(file: &mut File, line: &impl Serialize) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(line).map_err(io::Error::other)?;
    bytes.push(b'\n');
    file.write_all(&bytes)
}

/// The file of `kind` for the day of `t`, opened anew when the day turns.
fn day_file<'a>(
    dir: &Path,
    kind: &str,
    open: &'a mut Option<(String, File)>,
    t: u64,
) -> io::Result<&'a mut File> {
    let today = day(t);
    if open.as_ref().is_none_or(|(day, _)| *day != today) {
        let file = appending(&dir.join(kind).join(format!("{today}.jsonl")))?;
        *open = Some((today, file));
    }
    Ok(&mut open.as_mut().expect("opened above").1)
}

/// Compresses every day file before `today`, removing each plain file once
/// its compressed copy is whole on disk. Run off the meter's loop.
pub fn compress_closed(dir: &Path, today: &str) -> io::Result<usize> {
    let mut done = 0;
    for kind in [SERIES, MACHINE] {
        for entry in std::fs::read_dir(dir.join(kind))? {
            let path = entry?.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let Some(day) = name.strip_suffix(".jsonl") else {
                continue;
            };
            if day >= today {
                continue;
            }
            let packed = path.with_extension("jsonl.gz");
            let partial = path.with_extension("jsonl.gz.partial");
            {
                let mut input = File::open(&path)?;
                let output = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(&partial)?;
                let mut encoder =
                    flate2::write::GzEncoder::new(output, flate2::Compression::default());
                io::copy(&mut input, &mut encoder)?;
                encoder.finish()?.sync_all()?;
            }
            std::fs::rename(&partial, &packed)?;
            std::fs::remove_file(&path)?;
            done += 1;
        }
    }
    Ok(done)
}

/// A file from `from` to its end, from the first whole line on when
/// `from` is within one, maybe within a character; read as bytes and
/// decoded lossily.
pub fn tail_text(file: &mut File, from: u64) -> io::Result<String> {
    file.seek(SeekFrom::Start(from))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let whole = match from {
        0 => &bytes[..],
        _ => bytes
            .iter()
            .position(|b| *b == b'\n')
            .map_or(&[][..], |at| &bytes[at + 1..]),
    };
    Ok(String::from_utf8_lossy(whole).into_owned())
}

/// What the groups' record holds from its last `started` line on, read
/// back from the end in growing pieces. Each piece is taken a line at a
/// time, so only the groups open are held, however long ago the last start
/// was. A line that does not parse (cut short by a crash, or by where the
/// piece begins) is skipped.
fn since_last_start(path: &Path) -> io::Result<Before> {
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Before::default()),
        Err(error) => return Err(error),
    };
    let length = file.metadata()?.len();
    let mut piece = 256 * 1024u64;
    loop {
        let from = length.saturating_sub(piece);
        file.seek(SeekFrom::Start(from))?;
        let mut before = Before::default();
        let mut start_found = false;
        super::hours::each_line_of(&file, |line| match serde_json::from_str(line) {
            Ok(GroupEvent::Started(started)) => {
                start_found = true;
                before = Before {
                    last_at: Some(started.at),
                    open: started
                        .continuing
                        .into_iter()
                        .map(|open| (open.group.clone(), open))
                        .collect(),
                };
            }
            Ok(GroupEvent::Appeared(appeared)) => {
                before.last_at = before.last_at.max(Some(appeared.at));
                before.open.insert(
                    appeared.group.clone(),
                    OpenGroup {
                        group: appeared.group,
                        path: appeared.path,
                    },
                );
            }
            Ok(GroupEvent::Ended(ended)) => {
                before.last_at = before.last_at.max(Some(ended.noticed_at));
                before.open.remove(&ended.group);
            }
            Err(_) => {}
        })?;
        if start_found || from == 0 {
            return Ok(before);
        }
        piece *= 4;
    }
}

/// The `t` of the last whole line of a day file.
fn last_t(path: &Path) -> Option<u64> {
    let mut file = File::open(path).ok()?;
    let length = file.metadata().ok()?.len();
    let text = tail_text(&mut file, length.saturating_sub(64 * 1024)).ok()?;
    text.lines()
        .rev()
        .find_map(|line| serde_json::from_str::<serde_json::Value>(line).ok()?["t"].as_u64())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_host_contract::record::{
        FoundBy, GroupAppeared, GroupEnded, Measured, MeterStarted, RECORD_VERSION, SampleCadence,
    };

    fn appeared(group: &str, at: u64) -> GroupEvent {
        GroupEvent::Appeared(GroupAppeared {
            v: RECORD_VERSION,
            group: group.into(),
            at,
            path: format!("user.slice/{group}.scope"),
            unit: format!("{group}.scope"),
            uid: Some(1000),
            cadence: SampleCadence::Job,
            found: FoundBy::Event,
        })
    }

    fn started(at: u64, continuing: &[&str]) -> GroupEvent {
        GroupEvent::Started(MeterStarted {
            v: RECORD_VERSION,
            at,
            node: "n".into(),
            build: "b".into(),
            boot_id: "boot".into(),
            gap_from: None,
            continuing: continuing
                .iter()
                .map(|group| OpenGroup {
                    group: (*group).into(),
                    path: format!("user.slice/{group}.scope"),
                })
                .collect(),
        })
    }

    /// `hours.jsonl` only grows forward: an hour at or before the last,
    /// at this version, is kept out, also after a restart.
    #[test]
    fn the_hours_stay_in_time_order() {
        let dir = ahjo_testkit::fresh_dir("meter-store-hours");
        let (worked, _) = super::super::hours::work_out(
            &dir,
            &Default::default(),
            0,
            4 * super::super::hours::HOUR_MS,
            false,
        )
        .unwrap();
        {
            let mut store = Store::open(&dir).unwrap();
            assert!(store.hour(&worked[1]).unwrap());
            assert!(!store.hour(&worked[0]).unwrap(), "before the last");
            assert!(!store.hour(&worked[1]).unwrap(), "the last again");
            assert!(store.hour(&worked[2]).unwrap());
        }
        let mut store = Store::open(&dir).unwrap();
        assert!(!store.hour(&worked[2]).unwrap(), "read back at the start");
        assert!(store.hour(&worked[3]).unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A line of `hours.jsonl` cut inside a character is passed over: the
    /// hours after it are still read, so the last is the last.
    #[test]
    fn a_broken_line_does_not_hide_the_hours_after_it() {
        let dir = ahjo_testkit::fresh_dir("meter-store-broken");
        let (worked, _) = super::super::hours::work_out(
            &dir,
            &Default::default(),
            0,
            3 * super::super::hours::HOUR_MS,
            false,
        )
        .unwrap();
        let line = |h: &HourLoad| serde_json::to_vec(h).unwrap();
        let mut bytes = line(&worked[0]);
        bytes.extend(b"\n{\"hour\":\"\xc3");
        bytes.push(b'\n');
        bytes.extend(line(&worked[2]));
        bytes.push(b'\n');
        std::fs::write(dir.join(super::super::hours::HOURS), bytes).unwrap();
        let mut store = Store::open(&dir).unwrap();
        assert_eq!(store.last_hour(), Some(worked[2].hour));
        assert!(!store.hour(&worked[1]).unwrap(), "before the last");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A file read back from within a character reads from the next line.
    #[test]
    fn a_tail_starts_at_a_whole_line() {
        let dir = ahjo_testkit::fresh_dir("meter-store-tail");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("f");
        std::fs::write(&path, "ää\nnext\n").unwrap();
        let mut file = File::open(&path).unwrap();
        assert_eq!(tail_text(&mut file, 1).unwrap(), "next\n");
        assert_eq!(tail_text(&mut file, 0).unwrap(), "ää\nnext\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_open_groups_are_the_last_starts_and_what_changed_after_it() {
        let dir = ahjo_testkit::fresh_dir("meter-store");
        {
            let mut store = Store::open(&dir).unwrap();
            store.group(&started(1, &[])).unwrap();
            store.group(&appeared("a", 2)).unwrap();
            store.group(&appeared("b", 3)).unwrap();
            store.group(&started(10, &["a", "b"])).unwrap();
            store.group(&appeared("c", 11)).unwrap();
            store
                .group(&GroupEvent::Ended(GroupEnded {
                    v: RECORD_VERSION,
                    group: "a".into(),
                    at: Some(12),
                    noticed_at: 12,
                    last_sample_at: Some(11),
                    held_peak: None,
                    ending: Measured::not("x"),
                }))
                .unwrap();
        }
        // A crash cut the last line short.
        let mut groups = OpenOptions::new()
            .append(true)
            .open(dir.join(GROUPS))
            .unwrap();
        groups.write_all(br#"{"event":"appeared","gr"#).unwrap();
        drop(groups);

        let store = Store::open(&dir).unwrap();
        let before = store.before("2026-12-11").unwrap();
        let mut open: Vec<&str> = before.open.keys().map(String::as_str).collect();
        open.sort();
        assert_eq!(open, ["b", "c"]);
        assert_eq!(before.last_at, Some(12));
        let text = std::fs::read_to_string(dir.join(GROUPS)).unwrap();
        assert!(text.ends_with("\"gr\n"), "the cut line was ended");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The last start further back than the first piece read: what it went
    /// on with and what appeared since are still open.
    #[test]
    fn a_start_long_ago_is_read_back_to() {
        let dir = ahjo_testkit::fresh_dir("meter-store-long-ago");
        {
            let mut store = Store::open(&dir).unwrap();
            store.group(&started(1, &["before-it"])).unwrap();
            store.group(&started(2, &["on"])).unwrap();
            store.group(&appeared("early", 3)).unwrap();
            for n in 0..4000 {
                let group = format!("job-{n}");
                store.group(&appeared(&group, 4 + n)).unwrap();
                store
                    .group(&GroupEvent::Ended(GroupEnded {
                        v: RECORD_VERSION,
                        group,
                        at: Some(4 + n),
                        noticed_at: 4 + n,
                        last_sample_at: None,
                        held_peak: None,
                        ending: Measured::not("x"),
                    }))
                    .unwrap();
            }
        }
        assert!(std::fs::metadata(dir.join(GROUPS)).unwrap().len() > 2 * 256 * 1024);
        let before = Store::open(&dir).unwrap().before("2026-12-11").unwrap();
        let mut open: Vec<&str> = before.open.keys().map(String::as_str).collect();
        open.sort();
        assert_eq!(open, ["early", "on"]);
        assert_eq!(before.last_at, Some(4003));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_second_writer_is_refused_and_the_records_are_the_users_alone() {
        let dir = ahjo_testkit::fresh_dir("meter-lock");
        // A record made before with a wider mode is narrowed.
        std::fs::write(dir.join(ATTRIBUTION), "").unwrap();
        std::fs::set_permissions(
            dir.join(ATTRIBUTION),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
        let first = Store::open(&dir).unwrap();
        let second = Store::open(&dir).err().expect("one writer at a time");
        assert!(is_held(&second));
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&dir), 0o700);
        assert_eq!(mode(&dir.join(GROUPS)), 0o600);
        assert_eq!(mode(&dir.join(ATTRIBUTION)), 0o600);
        drop(first);
        assert!(Store::open(&dir).is_ok(), "free once the first has gone");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_closed_day_is_compressed_whole_and_today_is_left() {
        let dir = ahjo_testkit::fresh_dir("meter-compress");
        let mut store = Store::open(&dir).unwrap();
        let day_ms = 86_400_000;
        let yesterday = 1_797_000_000_000u64;
        for t in [yesterday, yesterday + 1, yesterday + day_ms] {
            store
                .machine(
                    &serde_json::from_value(serde_json::json!({
                        "v": 1, "t": t, "wsl": {"not_measured": "x"}, "cpu": {"not_measured": "x"},
                        "pressure": {"not_measured": "x"}, "windows": {"not_measured": "x"},
                        "gpu": {"not_measured": "x"}, "slices": {}, "disks": []
                    }))
                    .unwrap(),
                )
                .unwrap();
        }
        let today = day(yesterday + day_ms);
        assert_eq!(compress_closed(&dir, &today).unwrap(), 1);
        let packed = dir
            .join(MACHINE)
            .join(format!("{}.jsonl.gz", day(yesterday)));
        let mut text = String::new();
        flate2::read::GzDecoder::new(File::open(&packed).unwrap())
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text.lines().count(), 2);
        assert!(
            !dir.join(MACHINE)
                .join(format!("{}.jsonl", day(yesterday)))
                .exists()
        );
        assert!(dir.join(MACHINE).join(format!("{today}.jsonl")).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
