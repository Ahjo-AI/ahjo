//! The project's own check of a hands job: a program that is given the job's
//! folder and `--json`, and whose last line says what it found.

use std::path::{Path, PathBuf};
use std::time::Duration;

use ahjo_desk_contract::{CheckLine, JobCheck};
use ahjo_node_kit::program;
use serde::Deserialize;
use tokio::process::Command;

/// How long a check may take.
const LONGEST: Duration = Duration::from_secs(300);

/// The program, what it is given before the folder, and where it runs.
#[derive(Clone, Debug)]
pub(crate) struct JobChecker {
    pub command: Vec<String>,
    pub within: PathBuf,
}

#[derive(Deserialize)]
struct Said {
    ok: bool,
    summary: String,
    #[serde(default)]
    lines: Vec<CheckLine>,
}

impl JobChecker {
    /// What the check says of the job in `folder`. One that cannot run says
    /// why, and the job has not passed.
    pub async fn check(&self, folder: &Path) -> JobCheck {
        self.said(folder).await.unwrap_or_else(|why| JobCheck {
            summary: format!("The check could not run ({why}). The job's files are as they were."),
            ..JobCheck::default()
        })
    }

    async fn said(&self, folder: &Path) -> Result<JobCheck, String> {
        let (name, given) = self.command.split_first().ok_or("it has no command")?;
        let mut command = Command::new(name);
        command.args(given).arg(folder).arg("--json");
        command.current_dir(&self.within);
        let ran = program::run(command, name, b"", LONGEST).await?;
        let last = |text: &[u8]| {
            let text = String::from_utf8_lossy(text);
            text.trim().lines().last().map(str::to_owned)
        };
        let found: Option<Said> = last(&ran.said).and_then(|line| serde_json::from_str(&line).ok());
        let Some(Said { ok, summary, lines }) = found else {
            let why = last(&ran.complained);
            return Err(why.unwrap_or_else(|| format!("{}, and it said nothing", ran.status)));
        };
        Ok(JobCheck {
            ok: ok && ran.status.success(),
            summary,
            lines,
            ..JobCheck::default()
        })
    }
}
