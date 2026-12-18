//! Running a probe's program: on the user's login `PATH`, in a clean
//! environment, with nothing on its input and no terminal, in a process
//! group of its own that is killed whole at its deadline (and when it is done, so nothing
//! it started outlives it), and with private paths scrubbed from what it
//! says.

use std::{path::Path, process::Stdio, time::Duration};

use tokio::process::Command;

use crate::host::processes::private::Private;

/// The environment every probe runs in: the node's own is not passed on,
/// so a probe sees the user's `PATH` and home, and Homebrew and npm are
/// told not to update themselves or check for a newer self.
#[derive(Clone)]
pub(crate) struct Env {
    vars: Vec<(&'static str, String)>,
    private: Private,
}

impl Env {
    /// On `dirs`, which hold no private folder ([`super::path::login`]).
    pub(crate) fn on(dirs: &[String], private: Private) -> Env {
        let mut vars = vec![
            ("PATH", dirs.join(":")),
            ("LANG", "C.UTF-8".to_owned()),
            ("HOMEBREW_NO_AUTO_UPDATE", "1".to_owned()),
            ("HOMEBREW_NO_ENV_HINTS", "1".to_owned()),
            ("NO_UPDATE_NOTIFIER", "1".to_owned()),
            ("npm_config_update_notifier", "false".to_owned()),
        ];
        for name in ["HOME", "USER", "LOGNAME"] {
            if let Ok(value) = std::env::var(name) {
                vars.push((name, value));
            }
        }
        Env { vars, private }
    }

    /// What it keeps out of every probe and its words.
    pub(crate) fn private(&self) -> &Private {
        &self.private
    }

    /// `program` (a name looked up on the `PATH`, or a path) with `args`.
    pub(crate) fn command(&self, program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Command {
        let mut c = Command::new(program);
        c.args(args)
            .env_clear()
            .envs(self.vars.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null());
        c
    }

    /// Where `name` is on this `PATH`, as the shell would find it; never
    /// through a link into a private folder.
    pub(crate) fn find(&self, name: &str) -> Option<std::path::PathBuf> {
        let path = &self.vars.iter().find(|(k, _)| *k == "PATH")?.1;
        path.split(':')
            .map(|dir| Path::new(dir).join(name))
            .find(|file| {
                self.private
                    .real(file)
                    .is_ok_and(|real| super::path::runnable(&real))
            })
    }
}

/// What a probe's program printed.
pub(crate) struct Ran {
    pub stdout: String,
    pub stderr: String,
    /// Its exit code; none when a signal ended it.
    pub code: Option<i32>,
}

/// Runs `c` (`what` names it in a failure) for at most `within`, in a
/// session and process group of its own, with what `private` holds
/// scrubbed from what it says. A failure is one that kept it from finishing:
/// not found, or the deadline.
pub(crate) async fn output(
    mut c: Command,
    what: &str,
    within: Duration,
    private: &Private,
) -> Result<Ran, String> {
    c.stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // A session of its own, so a process group of its own and no
    // terminal: an interactive login shell started from a terminal would
    // otherwise be stopped for reading it, as a background job is.
    // SAFETY: setsid is async-signal-safe, and nothing else runs between
    // fork and exec.
    unsafe {
        c.pre_exec(|| {
            if libc::setsid() == -1 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = c.spawn().map_err(|e| format!("{what}: {e}"))?;
    // Whatever way this ends, in time, late or dropped, the group goes:
    // a helper it started holding its output open ends with it.
    let _group = Group(child.id());
    let out = tokio::time::timeout(within, child.wait_with_output())
        .await
        .map_err(|_| format!("{what} gave no answer in {} s", within.as_secs()))?
        .map_err(|e| format!("{what}: {e}"))?;
    Ok(Ran {
        stdout: private.scrub(&String::from_utf8_lossy(&out.stdout)),
        stderr: private.scrub(&String::from_utf8_lossy(&out.stderr)),
        code: out.status.code(),
    })
}

/// A probe's process group, killed when dropped.
struct Group(Option<u32>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(leader) = self.0.and_then(|id| libc::pid_t::try_from(id).ok()) {
            // SAFETY: a signal to a group this probe made; none left is
            // answered ESRCH.
            unsafe { libc::kill(-leader, libc::SIGKILL) };
        }
    }
}

impl Ran {
    /// Its own words for a failure: the end of what it said on standard
    /// error, or how it ended.
    pub(crate) fn failure(&self, what: &str) -> String {
        let words: String = self
            .stderr
            .lines()
            .rfind(|line| !line.trim().is_empty())
            .unwrap_or("")
            .chars()
            .take(300)
            .collect();
        match (words.is_empty(), self.code) {
            (false, _) => format!("{what}: {words}"),
            (true, Some(code)) => format!("{what} exited with {code}"),
            (true, None) => format!("{what} was ended by a signal"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_probe_past_its_deadline_takes_its_helpers_with_it() {
        let dir = std::env::temp_dir().join(format!("ahjo-probe-group-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pid_file = dir.join("helper.pid");
        let mut c = Command::new("/bin/sh");
        c.arg("-c")
            .arg("sleep 300 & echo $! > \"$1\"; wait")
            .arg("sh")
            .arg(&pid_file);
        let private = Private::read(Some(&dir.join("list.json")), None);
        let ran = output(c, "the probe", Duration::from_secs(1), &private).await;
        assert_eq!(
            ran.err().as_deref(),
            Some("the probe gave no answer in 1 s")
        );
        let helper: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        // Gone, or a zombie waiting to be reaped by whoever adopted it.
        let gone = || {
            std::fs::read_to_string(format!("/proc/{helper}/stat")).map_or(true, |stat| {
                stat.rsplit(')')
                    .next()
                    .is_some_and(|s| s.trim_start().starts_with('Z'))
            })
        };
        for _ in 0..50 {
            if gone() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(gone(), "the helper {helper} outlived its probe");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
