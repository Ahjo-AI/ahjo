//! Running a probe's program: on the user's login `PATH`, in a clean
//! environment, with nothing on its input and a deadline it is killed at.

use std::{path::Path, process::Stdio, time::Duration};

use tokio::process::Command;

/// The environment every probe runs in: the node's own is not passed on,
/// so a probe sees the user's `PATH` and home, and Homebrew and npm are
/// told not to update themselves or check for a newer self.
#[derive(Clone)]
pub(crate) struct Env {
    vars: Vec<(&'static str, String)>,
}

impl Env {
    pub(crate) fn on(dirs: &[String]) -> Env {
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
        Env { vars }
    }

    /// `program` (a name looked up on the `PATH`, or a path) with `args`.
    pub(crate) fn command(&self, program: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Command {
        let mut c = Command::new(program);
        c.args(args)
            .env_clear()
            .envs(self.vars.iter().map(|(k, v)| (k, v)))
            .stdin(Stdio::null())
            .kill_on_drop(true);
        c
    }

    /// Where `name` is on this `PATH`, as the shell would find it.
    pub(crate) fn find(&self, name: &str) -> Option<std::path::PathBuf> {
        let path = &self.vars.iter().find(|(k, _)| *k == "PATH")?.1;
        path.split(':')
            .map(|dir| Path::new(dir).join(name))
            .find(|file| super::path::runnable(file))
    }
}

/// What a probe's program printed.
pub(crate) struct Ran {
    pub stdout: String,
    pub stderr: String,
    /// Its exit code; none when a signal ended it.
    pub code: Option<i32>,
}

/// Runs `c` (`what` names it in a failure) for at most `within`. A failure
/// is one that kept it from finishing: not found, or the deadline.
pub(crate) async fn output(mut c: Command, what: &str, within: Duration) -> Result<Ran, String> {
    let out = tokio::time::timeout(within, c.output())
        .await
        .map_err(|_| format!("{what} gave no answer in {} s", within.as_secs()))?
        .map_err(|e| format!("{what}: {e}"))?;
    Ok(Ran {
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        code: out.status.code(),
    })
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
