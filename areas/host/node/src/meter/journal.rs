//! How a unit ended, from the user journal: systemd's lines for the unit
//! and, after an OOM kill, the kernel's line naming the ceiling it hit.
//! Each line is found by its message id, never by its words.
//!
//! Read from the journal on 2026-12-11 (ahjo-qznb): a heavy scope's end
//! has a resources line with `CPU_USAGE_NSEC` (`MEMORY_PEAK` on none seen)
//! only sometimes: 54 of 68 scopes in six hours had one, and of 14 measured
//! that evening only 7, so a scope's ending is often not measured and its
//! last sample is the best known. A kill adds systemd's
//! OOM line or systemd-oomd's with `N_PROCESSES`, then a failure line
//! with `UNIT_RESULT=oom-kill`. The kernel's `oom-kill:` line names
//! `oom_memcg`, but the journal kept 2 of 16 since 2026-12-08, so it is
//! read when present and never relied on.
//!
//! Why so many ends say nothing (read 2026-12-18, ahjo-kxbt): systemd 255
//! logs a unit's resources line at info only when something in it is
//! "mentionworthy" (a second of CPU, or its IO and IP limits), and at
//! debug otherwise; the user manager runs at `LogLevel=info`, so the
//! debug line is never sent. A scope logs no "Deactivated successfully"
//! either. So a scope that ends cleanly having used little leaves only
//! its start: of a week's 1994 heavy scopes, 397 left nothing at their
//! end, and each of them that was sampled had used under a second of CPU
//! (every one with a resources line had used a second or more). A
//! failure is logged at warning or notice whatever it used ("Failed with
//! result", systemd's OOM line, systemd-oomd's). So a journal read that
//! holds no line on the end is recorded as such, an ending with no
//! result, and readers take it as clean. Two things could still hide a
//! failure: journald's rate limiting dropping the line (it suppressed
//! nothing that week), and a failure line written later than the read's
//! window (`ENDING_LATE_MS` after the end, read
//! `ending_after` later; the lines seen carry the end's own time). A
//! read that fails or times out is not an answer and stays not measured.

use std::path::Path;
use std::time::Duration;

use ahjo_host_contract::record::GroupEnding;

use crate::host::units::journal::message::{
    CONSUMED as RESOURCES, DEACTIVATED, FAILED, KERNEL_OOM, OOMD, STOPPED,
};

/// How long one journal read may take.
const TIMEOUT: Duration = Duration::from_secs(20);

/// The unit's end, from its lines between `from` and `until` (Unix
/// milliseconds). `path` is the group's path below the cgroup root, to
/// find the kernel's line for it. A journal that holds no line on the end
/// gives an ending with no result: a clean end said nothing (see the
/// module's doc).
pub async fn ending(
    journalctl: &Path,
    unit: &str,
    path: &str,
    from: u64,
    until: u64,
) -> Result<GroupEnding, String> {
    let window = [
        format!("--since=@{}", from / 1000),
        format!("--until=@{}", until.div_ceil(1000)),
    ];
    let lines = read(
        journalctl,
        &["--user"],
        &window,
        &[format!("USER_UNIT={unit}")],
    )
    .await?;
    let mut ending = of_unit(&lines, unit, from * 1000).unwrap_or_default();
    if ending.kernel_oom_kills > 0 {
        // The kernel's lines are in the system journal; not readable is
        // only a missing detail.
        if let Ok(kernel) = read(journalctl, &[], &window, &["_TRANSPORT=kernel".into()]).await {
            ending.oom_memcg = oom_memcg(&kernel, path);
        }
    }
    Ok(ending)
}

async fn read(
    journalctl: &Path,
    scope: &[&str],
    window: &[String],
    matches: &[String],
) -> Result<Vec<serde_json::Value>, String> {
    let output = tokio::process::Command::new(journalctl)
        .args(scope)
        .args(["--output=json", "--no-pager", "--quiet"])
        .args(window)
        .args(matches)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(TIMEOUT, output)
        .await
        .map_err(|_| "journalctl did not answer in time".to_owned())?
        .map_err(|error| format!("journalctl: {error}"))?;
    if !output.status.success() {
        return Err(format!("journalctl {}", output.status));
    }
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect())
}

fn field<'a>(entry: &'a serde_json::Value, name: &str) -> Option<&'a str> {
    entry[name].as_str()
}

fn number<T: std::str::FromStr>(entry: &serde_json::Value, name: &str) -> Option<T> {
    field(entry, name)?.parse().ok()
}

/// The ending told by `unit`'s lines at or after `from_usec`; `None` when
/// there are none.
pub fn of_unit(entries: &[serde_json::Value], unit: &str, from_usec: u64) -> Option<GroupEnding> {
    let mut ending = GroupEnding::default();
    let mut said = false;
    let mut deactivated = false;
    for entry in entries {
        let at: u64 = number(entry, "__REALTIME_TIMESTAMP").unwrap_or(0);
        if field(entry, "USER_UNIT") != Some(unit) || at < from_usec {
            continue;
        }
        match field(entry, "MESSAGE_ID") {
            Some(RESOURCES) => {
                ending.cpu_usec = number::<u64>(entry, "CPU_USAGE_NSEC").map(|ns| ns / 1000);
                ending.memory_peak = number(entry, "MEMORY_PEAK");
                ending.swap_peak = number(entry, "MEMORY_SWAP_PEAK");
            }
            Some(FAILED) => ending.result = field(entry, "UNIT_RESULT").map(str::to_owned),
            Some(DEACTIVATED) => deactivated = true,
            Some(STOPPED) => {
                ending.stopped = true;
                deactivated = true;
            }
            Some(KERNEL_OOM) => ending.kernel_oom_kills += 1,
            Some(OOMD) => {
                *ending.oomd_killed.get_or_insert(0) +=
                    number::<u32>(entry, "N_PROCESSES").unwrap_or(1);
            }
            _ => continue,
        }
        said = true;
    }
    if ending.result.is_none() && (deactivated || ending.cpu_usec.is_some()) {
        ending.result = Some("success".into());
    }
    said.then_some(ending)
}

/// The cgroup whose ceiling the kernel acted on when it killed in the
/// group at `path`, from its `oom-kill:` line, as a path below the root.
/// The kernel writes paths from its own root (`/wsl-user/distro-280/…`
/// on WSL), so both are cut back to where the cgroup root's tops begin.
pub fn oom_memcg(entries: &[serde_json::Value], path: &str) -> Option<String> {
    let top = path.split('/').next()?;
    let below = |kernel_path: &str| {
        kernel_path
            .find(&format!("/{top}/"))
            .map(|at| kernel_path[at + 1..].to_owned())
    };
    entries.iter().rev().find_map(|entry| {
        let message = field(entry, "MESSAGE")?;
        let fields = message.strip_prefix("oom-kill:")?;
        let value = |name: &str| {
            fields
                .split(',')
                .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
        };
        let task = below(value("task_memcg")?)?;
        (task == path || task.starts_with(&format!("{path}/")))
            .then(|| below(value("oom_memcg")?))
            .flatten()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const UNIT: &str = "heavy-93808460a6c54cae90c98cab78ec5c5b.scope";

    fn line(id: &str, at: u64, extra: serde_json::Value) -> serde_json::Value {
        let mut entry = json!({
            "MESSAGE_ID": id,
            "USER_UNIT": UNIT,
            "__REALTIME_TIMESTAMP": at.to_string(),
        });
        entry
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        entry
    }

    /// A journalctl that prints `out` and exits with `code`.
    fn journalctl(label: &str, out: &str, code: i32) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = ahjo_testkit::fresh_dir(label);
        let path = dir.join("journalctl");
        std::fs::write(
            &path,
            format!("#!/bin/sh\ncat <<'EOF'\n{out}\nEOF\nexit {code}\n"),
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// A scope that ended cleanly having used little leaves only its
    /// start: read, that is an ending with no result, not an unread one.
    /// A journal that cannot be read is no answer.
    #[tokio::test]
    async fn a_quiet_end_is_an_ending_with_no_result_and_a_failed_read_is_none() {
        let started = line(
            crate::host::units::journal::message::JOB_DONE,
            1_500_000,
            json!({"JOB_RESULT": "done"}),
        );
        let quiet = journalctl("journal-quiet", &started.to_string(), 0);
        let ending = ending(&quiet, UNIT, "user.slice/heavy.scope", 1_000, 3_000)
            .await
            .expect("the journal was read");
        assert_eq!(ending, GroupEnding::default());

        let broken = journalctl("journal-broken", "", 1);
        assert!(
            ending_of(&broken).await.is_err(),
            "a failed read stays not measured"
        );
    }

    async fn ending_of(journalctl: &std::path::Path) -> Result<GroupEnding, String> {
        ending(journalctl, UNIT, "user.slice/heavy.scope", 1_000, 3_000).await
    }

    #[test]
    fn an_oomd_kill_is_told_from_the_kernels_and_the_cpu_is_systemds_final_figure() {
        // As the journal held them for heavy-9380… on 2026-12-09.
        let lines = vec![
            line(OOMD, 2_000, json!({"N_PROCESSES": "2"})),
            line(FAILED, 2_001, json!({"UNIT_RESULT": "oom-kill"})),
            line(
                RESOURCES,
                2_002,
                json!({"CPU_USAGE_NSEC": "4508886886000", "MEMORY_PEAK": "17179869184"}),
            ),
        ];
        let ending = of_unit(&lines, UNIT, 1_000).unwrap();
        assert_eq!(ending.result.as_deref(), Some("oom-kill"));
        assert_eq!(ending.oomd_killed, Some(2));
        assert_eq!(ending.kernel_oom_kills, 0);
        assert_eq!(ending.cpu_usec, Some(4_508_886_886));
        assert_eq!(ending.memory_peak, Some(17_179_869_184));
        assert_eq!(ending.swap_peak, None);
    }

    #[test]
    fn a_clean_end_is_success_and_lines_before_the_group_or_of_another_unit_do_not_count() {
        let earlier = line(FAILED, 500, json!({"UNIT_RESULT": "oom-kill"}));
        let mut other = line(KERNEL_OOM, 2_000, json!({}));
        other["USER_UNIT"] = json!("ahjo.service");
        let lines = vec![
            earlier,
            other,
            line(DEACTIVATED, 2_000, json!({})),
            line(RESOURCES, 2_001, json!({"CPU_USAGE_NSEC": "2600406000"})),
        ];
        let ending = of_unit(&lines, UNIT, 1_000).unwrap();
        assert_eq!(ending.result.as_deref(), Some("success"));
        assert_eq!(ending.kernel_oom_kills, 0);
        assert!(!ending.stopped);
        assert_eq!(of_unit(&lines[..1], UNIT, 1_000), None, "nothing after it");
    }

    #[test]
    fn the_kernels_line_names_which_ceiling_was_hit() {
        let scope = "user.slice/user-1000.slice/user@1000.service/heavyjobs.slice/heavy-1.scope";
        let kernel = |oom: &str, task: &str| {
            json!({"MESSAGE": format!(
                "oom-kill:constraint=CONSTRAINT_MEMCG,nodemask=(null),cpuset=user.slice,mems_allowed=0,\
            oom_memcg=/wsl-user/distro-280/{oom},task_memcg=/wsl-user/distro-280/{task},task=python3,pid=17513,uid=1000"
            )})
        };
        let pool = "user.slice/user-1000.slice/user@1000.service/heavyjobs.slice";
        assert_eq!(
            oom_memcg(&[kernel(scope, scope)], scope).as_deref(),
            Some(scope),
            "its own ceiling"
        );
        assert_eq!(
            oom_memcg(&[kernel(pool, scope)], scope).as_deref(),
            Some(pool),
            "the pool's"
        );
        let other = format!("{pool}/heavy-2.scope");
        assert_eq!(oom_memcg(&[kernel(&other, &other)], scope), None);
    }
}
