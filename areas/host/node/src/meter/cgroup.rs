//! One cgroup's counters, read from its folder in cgroupfs. Parsing is
//! apart from reading, so the parsers are tested on the kernel's text.

use std::io::ErrorKind;
use std::path::Path;

use ahjo_host_contract::record::{GroupSample, Measured, RECORD_VERSION, SliceSample};

/// A group's folder was removed while it was read: it has ended.
#[derive(Debug, PartialEq, Eq)]
pub struct Gone;

/// What one of a cgroup's files said.
enum Read {
    Text(String),
    /// The file is not there in a folder that is (a controller not enabled
    /// for this group), or could not be read.
    Missing(String),
}

fn read(dir: &Path, file: &str) -> Result<Read, Gone> {
    match std::fs::read_to_string(dir.join(file)) {
        Ok(text) => Ok(Read::Text(text)),
        Err(error) if error.kind() == ErrorKind::NotFound && !dir.exists() => Err(Gone),
        // A removed cgroup's open files answer ENODEV.
        Err(error) if error.raw_os_error() == Some(libc::ENODEV) => Err(Gone),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            Ok(Read::Missing(format!("{file} is not there")))
        }
        Err(error) => Ok(Read::Missing(format!("{file}: {error}"))),
    }
}

/// A `key value` line's value from a flat-keyed file (`memory.stat`,
/// `memory.events`, `cpu.stat`).
pub fn keyed(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next()? == key).then(|| words.next()?.parse().ok())?
    })
}

/// The `total=` of a pressure file's `some` or `full` line, in
/// microseconds.
pub fn pressure_total(text: &str, kind: &str) -> Option<u64> {
    text.lines()
        .find(|line| line.split_whitespace().next() == Some(kind))?
        .split_whitespace()
        .find_map(|field| field.strip_prefix("total="))?
        .parse()
        .ok()
}

/// `memory.max`: `None` for `max`, no ceiling of its own.
pub fn ceiling(text: &str) -> Option<Option<u64>> {
    match text.trim() {
        "max" => Some(None),
        number => number.parse().ok().map(Some),
    }
}

/// The files of one cgroup, each read once.
struct Files {
    stat: Read,
    events: Read,
    current: Read,
    peak: Read,
    swap: Read,
    swap_peak: Read,
    max: Read,
    memory_pressure: Read,
    io_pressure: Read,
    cpu: Read,
    pids: Read,
}

impl Files {
    /// A group's files, or with `group` false the fewer a slice's line
    /// holds.
    fn read(dir: &Path, group: bool) -> Result<Files, Gone> {
        let skipped = || Read::Missing(String::new());
        let only_group = |file| -> Result<Read, Gone> {
            if group {
                read(dir, file)
            } else {
                Ok(skipped())
            }
        };
        Ok(Files {
            stat: read(dir, "memory.stat")?,
            events: read(dir, "memory.events")?,
            current: read(dir, "memory.current")?,
            peak: only_group("memory.peak")?,
            swap: read(dir, "memory.swap.current")?,
            swap_peak: only_group("memory.swap.peak")?,
            max: read(dir, "memory.max")?,
            memory_pressure: read(dir, "memory.pressure")?,
            io_pressure: only_group("io.pressure")?,
            cpu: read(dir, "cpu.stat")?,
            pids: only_group("pids.current")?,
        })
    }
}

fn from<T>(file: &Read, parse: impl Fn(&str) -> Option<T>, what: &str) -> Measured<T> {
    match file {
        Read::Text(text) => parse(text)
            .map(Measured::Value)
            .unwrap_or_else(|| Measured::not(format!("no {what} in the kernel's text"))),
        Read::Missing(why) => Measured::not(why.clone()),
    }
}

fn number(text: &str) -> Option<u64> {
    text.trim().parse().ok()
}

/// One sample of the group at `dir`, or [`Gone`] if it ended meanwhile.
pub fn sample(dir: &Path, group: &str, t: u64) -> Result<GroupSample, Gone> {
    let f = Files::read(dir, true)?;
    let stat = |key: &'static str| from(&f.stat, move |s| keyed(s, key), key);
    Ok(GroupSample {
        v: RECORD_VERSION,
        group: group.to_owned(),
        t,
        current: from(&f.current, number, "memory.current"),
        memory_peak: from(&f.peak, number, "memory.peak"),
        anon: stat("anon"),
        shmem: stat("shmem"),
        kernel: stat("kernel"),
        file: stat("file"),
        file_mapped: stat("file_mapped"),
        held_peak: None,
        swap: from(&f.swap, number, "memory.swap.current"),
        swap_peak: from(&f.swap_peak, number, "memory.swap.peak"),
        ceiling: from(&f.max, ceiling, "memory.max"),
        ceiling_hits: from(&f.events, |s| keyed(s, "max"), "max"),
        oom_kills: from(&f.events, |s| keyed(s, "oom_kill"), "oom_kill"),
        refaults_file: stat("workingset_refault_file"),
        major_faults: stat("pgmajfault"),
        mem_pressure_some_us: from(&f.memory_pressure, |s| pressure_total(s, "some"), "some"),
        mem_pressure_full_us: from(&f.memory_pressure, |s| pressure_total(s, "full"), "full"),
        io_pressure_some_us: from(&f.io_pressure, |s| pressure_total(s, "some"), "some"),
        cpu_usec: from(&f.cpu, |s| keyed(s, "usage_usec"), "usage_usec"),
        pids: from(&f.pids, number, "pids.current"),
    })
}

/// What the group at `dir` holds now that cannot be dropped (anonymous,
/// shared and kernel memory), or `None` when it cannot be read whole.
pub fn held(dir: &Path) -> Option<u64> {
    held_in(&stat(dir)?)
}

/// The text of the `memory.stat` of the group at `dir`.
pub fn stat(dir: &Path) -> Option<String> {
    std::fs::read_to_string(dir.join("memory.stat")).ok()
}

/// [`held`] in the text of a `memory.stat`.
pub fn held_in(stat: &str) -> Option<u64> {
    Some(own_in(stat)? + keyed(stat, "kernel")?)
}

/// Of that, what programs put there: all but the kernel's.
pub fn own_in(stat: &str) -> Option<u64> {
    Some(keyed(stat, "anon")? + keyed(stat, "shmem")?)
}

/// A slice's totals, or [`Gone`] if it was removed meanwhile.
pub fn slice(dir: &Path) -> Result<SliceSample, Gone> {
    let f = Files::read(dir, false)?;
    let stat = |key: &'static str| from(&f.stat, move |s| keyed(s, key), key);
    Ok(SliceSample {
        current: from(&f.current, number, "memory.current"),
        anon: stat("anon"),
        file: stat("file"),
        swap: from(&f.swap, number, "memory.swap.current"),
        ceiling: from(&f.max, ceiling, "memory.max"),
        oom_kills: from(&f.events, |s| keyed(s, "oom_kill"), "oom_kill"),
        mem_pressure_some_us: from(&f.memory_pressure, |s| pressure_total(s, "some"), "some"),
        mem_pressure_full_us: from(&f.memory_pressure, |s| pressure_total(s, "full"), "full"),
        cpu_usec: from(&f.cpu, |s| keyed(s, "usage_usec"), "usage_usec"),
    })
}

/// The processes in the group, as `cgroup.procs` lists them.
pub fn processes(dir: &Path) -> Vec<u32> {
    std::fs::read_to_string(dir.join("cgroup.procs"))
        .map(|text| text.lines().filter_map(|l| l.trim().parse().ok()).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAT: &str = "anon 356515840\nfile 11596988416\nkernel 21430272\nshmem 0\n\
file_mapped 11538169856\nworkingset_refault_file 4200\npgmajfault 77\n";
    const PRESSURE: &str = "some avg10=0.00 avg60=1.20 avg300=0.40 total=28013\n\
full avg10=0.00 avg60=0.00 avg300=0.00 total=1511\n";

    #[test]
    fn the_kernels_flat_keys_and_pressure_totals_are_read_by_name() {
        assert_eq!(keyed(STAT, "anon"), Some(356_515_840));
        assert_eq!(keyed(STAT, "file_mapped"), Some(11_538_169_856));
        assert_eq!(keyed(STAT, "file"), Some(11_596_988_416), "not file_mapped");
        assert_eq!(keyed(STAT, "absent"), None);
        assert_eq!(pressure_total(PRESSURE, "some"), Some(28013));
        assert_eq!(pressure_total(PRESSURE, "full"), Some(1511));
        assert_eq!(ceiling("max\n"), Some(None));
        assert_eq!(ceiling("11811160064\n"), Some(Some(11_811_160_064)));
    }

    fn fake_group(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        for (file, text) in [
            ("memory.stat", STAT),
            (
                "memory.events",
                "low 0\nhigh 0\nmax 74970\noom 0\noom_kill 0\n",
            ),
            ("memory.current", "11811160064\n"),
            ("memory.swap.current", "0\n"),
            ("memory.peak", "8192\n"),
            ("memory.swap.peak", "0\n"),
            ("memory.max", "11811160064\n"),
            ("memory.pressure", PRESSURE),
            ("cpu.stat", "usage_usec 9000\nuser_usec 8000\n"),
            ("pids.current", "3\n"),
        ] {
            std::fs::write(dir.join(file), text).unwrap();
        }
    }

    #[test]
    fn a_missing_file_is_not_measured_and_a_removed_folder_is_gone() {
        let root = ahjo_testkit::fresh_dir("meter-cgroup");
        let dir = root.join("heavy-x.scope");
        fake_group(&dir);
        let sample = sample(&dir, "b:1", 5).unwrap();
        assert_eq!(sample.anon, Measured::Value(356_515_840));
        assert_eq!(sample.ceiling_hits, Measured::Value(74970));
        assert_eq!(sample.ceiling, Measured::Value(Some(11_811_160_064)));
        assert_eq!(sample.cpu_usec, Measured::Value(9000));
        assert_eq!(
            sample.io_pressure_some_us,
            Measured::not("io.pressure is not there"),
            "never zero"
        );
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(super::sample(&dir, "b:1", 6), Err(Gone));
        std::fs::remove_dir_all(root).unwrap();
    }
}
