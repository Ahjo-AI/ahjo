//! The machine's line each minute: Linux's memory, CPU and pressure from
//! `/proc`, each slice's totals, Windows' memory with the WSL VM's share,
//! and the graphics card and disks from the node's own minute reading, so the card
//! is asked once a minute, not twice.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use ahjo_host_contract::Reading;
use ahjo_host_contract::record::{
    CpuCounters, DiskSample, GpuSample, LinuxMemory, MachinePressure, MachineSample, Measured,
    RECORD_VERSION, SliceSample, WindowsMemory,
};

use super::cgroup;

/// How long Windows may take to answer.
const WINDOWS_TIMEOUT: Duration = Duration::from_secs(5);

/// One query for Windows' memory and the WSL VM's working set: total and
/// free physical memory, the commit limit and what is left of it (all in
/// KiB), and the working set in bytes. It answered in 0.42 s on
/// 2026-12-11.
const WINDOWS_QUERY: &str = "$o = Get-CimInstance Win32_OperatingSystem; \
$v = (Get-Process -Name vmmemWSL -ErrorAction SilentlyContinue | Measure-Object WorkingSet64 -Sum).Sum; \
'{0} {1} {2} {3} {4}' -f $o.TotalVisibleMemorySize, $o.FreePhysicalMemory, \
$o.TotalVirtualMemorySize, $o.FreeVirtualMemory, [int64]$v";

/// The parts of the machine's line read at the minute, before Windows
/// answers.
pub struct Linux {
    pub t: u64,
    wsl: Measured<LinuxMemory>,
    cpu: Measured<CpuCounters>,
    pressure: Measured<MachinePressure>,
    slices: BTreeMap<String, Measured<SliceSample>>,
    gpu: Measured<Vec<GpuSample>>,
    disks: Vec<DiskSample>,
}

/// Reads Linux's side now: `/proc` under `proc`, and each of `slices`
/// below `root`, with the graphics card and disks from `reading`.
pub fn linux(t: u64, proc: &Path, root: &Path, slices: &[PathBuf], reading: &Reading) -> Linux {
    let text = |file: &str| {
        std::fs::read_to_string(proc.join(file)).map_err(|error| format!("{file}: {error}"))
    };
    Linux {
        t,
        wsl: text("meminfo").and_then(|text| meminfo(&text)).into(),
        cpu: text("stat").and_then(|text| cpu(&text, ticks())).into(),
        pressure: pressure(&|kind| text(&format!("pressure/{kind}"))).into(),
        slices: slices
            .iter()
            .map(|rel| {
                let sample = cgroup::slice(&root.join(rel))
                    .map_or_else(|_| Measured::not("removed while read"), Measured::Value);
                (rel.to_string_lossy().into_owned(), sample)
            })
            .collect(),
        gpu: if reading.gpus.is_empty() {
            Measured::not(
                reading
                    .gpu_reason
                    .clone()
                    .unwrap_or_else(|| "no graphics card reported".into()),
            )
        } else {
            Measured::Value(
                reading
                    .gpus
                    .iter()
                    .map(|gpu| GpuSample {
                        name: gpu.name.clone(),
                        used: gpu.memory.map(|m| m.used),
                        total: gpu.memory.map(|m| m.total),
                        util: gpu.util,
                    })
                    .collect(),
            )
        },
        disks: reading
            .disks
            .iter()
            .map(|disk| DiskSample {
                name: disk.name.clone(),
                used: disk.used,
                total: disk.total,
            })
            .collect(),
    }
}

impl Linux {
    pub fn with(self, windows: Measured<WindowsMemory>) -> MachineSample {
        MachineSample {
            v: RECORD_VERSION,
            t: self.t,
            wsl: self.wsl,
            cpu: self.cpu,
            pressure: self.pressure,
            windows,
            gpu: self.gpu,
            slices: self.slices,
            disks: self.disks,
        }
    }
}

fn ticks() -> u64 {
    match unsafe { libc::sysconf(libc::_SC_CLK_TCK) } {
        ticks if ticks > 0 => ticks as u64,
        _ => 100,
    }
}

fn kib(meminfo: &str, name: &str) -> Option<u64> {
    meminfo
        .lines()
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
        .and_then(|rest| rest.split_whitespace().next()?.parse::<u64>().ok())
        .map(|kib| kib * 1024)
}

pub fn meminfo(text: &str) -> Result<LinuxMemory, String> {
    let field = |name: &str| kib(text, name).ok_or_else(|| format!("no {name} in meminfo"));
    Ok(LinuxMemory {
        total: field("MemTotal")?,
        available: field("MemAvailable")?,
        swap_total: field("SwapTotal")?,
        swap_free: field("SwapFree")?,
        free: kib(text, "MemFree"),
        file_cache: match (
            kib(text, "Cached"),
            kib(text, "Buffers"),
            kib(text, "Shmem"),
        ) {
            (Some(cached), Some(buffers), Some(shmem)) => {
                Some((cached + buffers).saturating_sub(shmem))
            }
            _ => None,
        },
    })
}

/// The `cpu ` line of `/proc/stat` as microseconds: busy is everything but
/// idle and iowait; guest time is already in user time.
pub fn cpu(text: &str, ticks_per_second: u64) -> Result<CpuCounters, String> {
    let fields: Vec<u64> = text
        .lines()
        .find(|line| line.starts_with("cpu "))
        .ok_or("no cpu line in stat")?
        .split_whitespace()
        .skip(1)
        .filter_map(|field| field.parse().ok())
        .collect();
    if fields.len() < 8 {
        return Err("a short cpu line in stat".into());
    }
    let total: u64 = fields.iter().take(8).sum();
    let idle = fields[3] + fields[4];
    let usec = |ticks: u64| ticks * 1_000_000 / ticks_per_second;
    Ok(CpuCounters {
        busy_usec: usec(total - idle),
        total_usec: usec(total),
    })
}

fn pressure(read: &dyn Fn(&str) -> Result<String, String>) -> Result<MachinePressure, String> {
    let total = |kind: &str, line: &str| {
        let text = read(kind)?;
        cgroup::pressure_total(&text, line).ok_or_else(|| format!("no {line} in {kind} pressure"))
    };
    Ok(MachinePressure {
        memory_some_us: total("memory", "some")?,
        memory_full_us: total("memory", "full")?,
        io_some_us: total("io", "some")?,
        io_full_us: total("io", "full")?,
        cpu_some_us: total("cpu", "some")?,
    })
}

/// Windows' memory, asked through `powershell` (WSL's interop), or why
/// not.
pub async fn windows(powershell: Option<&Path>) -> Measured<WindowsMemory> {
    let Some(powershell) = powershell else {
        return Measured::not("Windows is not reachable from this node");
    };
    let output = tokio::process::Command::new(powershell)
        .args(["-NoProfile", "-NonInteractive", "-Command", WINDOWS_QUERY])
        // Interop needs a Windows folder to start in: the drive it is on.
        .current_dir(
            powershell
                .ancestors()
                .find(|dir| dir.parent() == Some(Path::new("/mnt")))
                .unwrap_or(Path::new("/")),
        )
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    match tokio::time::timeout(WINDOWS_TIMEOUT, output).await {
        Err(_) => Measured::not("Windows did not answer within 5 s"),
        Ok(Err(error)) => Measured::not(format!("powershell: {error}")),
        Ok(Ok(output)) if !output.status.success() => {
            Measured::not(format!("powershell {}", output.status))
        }
        Ok(Ok(output)) => parse_windows(&String::from_utf8_lossy(&output.stdout)).into(),
    }
}

pub fn parse_windows(text: &str) -> Result<WindowsMemory, String> {
    let numbers: Vec<u64> = text
        .split_whitespace()
        .map(|word| word.parse::<u64>())
        .collect::<Result<_, _>>()
        .map_err(|_| format!("Windows answered {:?}", text.trim()))?;
    let [total, free, limit, limit_free, working_set] = numbers[..] else {
        return Err(format!("Windows answered {:?}", text.trim()));
    };
    Ok(WindowsMemory {
        total: total * 1024,
        available: free * 1024,
        committed: limit.saturating_sub(limit_free) * 1024,
        commit_limit: limit * 1024,
        vm_working_set: working_set,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_answers_in_kib_and_the_working_set_in_bytes() {
        // As Windows answered on 2026-12-11, with the commit figures.
        let windows = parse_windows("64644628 14771744 74644628 9298984 25202970624\r\n").unwrap();
        assert_eq!(windows.total, 64_644_628 * 1024);
        assert_eq!(windows.available, 14_771_744 * 1024);
        assert_eq!(windows.committed, (74_644_628 - 9_298_984) * 1024);
        assert_eq!(windows.vm_working_set, 25_202_970_624);
        assert!(parse_windows("").is_err());
        assert!(parse_windows("Get-CimInstance : Access denied").is_err());
    }

    #[test]
    fn meminfo_reads_the_file_cache_less_shared_memory() {
        let text = "MemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 700 kB\n\
                    Buffers: 50 kB\nCached: 500 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n\
                    Shmem: 30 kB\n";
        let m = meminfo(text).unwrap();
        assert_eq!(m.free, Some(100 * 1024));
        assert_eq!(m.file_cache, Some(520 * 1024));
        assert_eq!(
            m.file_cache_given_back(),
            Some(520 * 1024),
            "within the room"
        );
        let tight = LinuxMemory {
            available: 400 * 1024,
            ..m
        };
        assert_eq!(
            tight.file_cache_given_back(),
            Some(300 * 1024),
            "held to the room"
        );
        let old = meminfo("MemTotal: 1 kB\nMemAvailable: 1 kB\nSwapTotal: 0 kB\nSwapFree: 0 kB\n")
            .unwrap();
        assert_eq!(old.file_cache_given_back(), None);
    }

    #[test]
    fn cpu_counts_iowait_as_idle_in_microseconds() {
        let stat = "cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 1 2 3 4\n";
        let cpu = cpu(stat, 100).unwrap();
        assert_eq!(cpu.total_usec, 10_000_000);
        assert_eq!(cpu.busy_usec, 1_500_000);
    }

    #[test]
    fn this_machines_proc_reads_whole() {
        let reading = Reading::default();
        let line = linux(1, Path::new("/proc"), Path::new("/nowhere"), &[], &reading)
            .with(Measured::not("x"));
        if cfg!(target_os = "linux") {
            assert!(line.wsl.value().is_some_and(|m| m.available <= m.total));
            assert!(line.cpu.value().is_some());
        }
        assert_eq!(line.gpu, Measured::not("no graphics card reported"));
    }
}
