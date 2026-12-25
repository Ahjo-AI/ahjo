//! Reads one Beads store through `bd --json`, run in its project folder.
//! Creates items through the same isolated store environment.

use std::path::Path;
use std::time::Duration;

use ahjo_issue_contract::Create;
use anyhow::{Context, Result, bail};
use tokio::process::Command;

use super::tree;

/// How long one `bd` call may take before it counts as failed.
const TIMEOUT: Duration = Duration::from_secs(30);

/// How long an answer waits for the stores that changed to be read again
/// before it tells them as last read. bd prints a whole store in 1 to 2 s,
/// and in many more while others use it (ahjo-k1dq.18).
pub(super) const PATIENCE: Duration = Duration::from_millis(500);

/// The bd program: `bd` on the path, or another for tests.
#[derive(Debug, Clone)]
pub struct Bd {
    program: String,
    timeout: Duration,
    patience: Duration,
}

/// What a read given up on asks for.
pub(super) const TRY_AGAIN: &str = "; try again in a minute";

/// What a bd call does to its store, which decides what a call that never
/// answered may have left behind.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Does {
    Read,
    Change,
}

/// A bd call given up because no answer came in time. A store lets one bd
/// in at a time, reads too, so calls from many agents wait for each other
/// (srv-sd2k).
#[derive(Debug)]
struct Busy {
    folder: String,
    waited: Duration,
    does: Does,
}
impl std::fmt::Display for Busy {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Busy { folder, waited, .. } = self;
        write!(
            f,
            "the Beads store in {folder} is busy: bd gave no answer in {} s",
            waited.as_secs()
        )?;
        f.write_str(match self.does {
            Does::Read => TRY_AGAIN,
            Does::Change => {
                "; the change may have been made or not, so look at the store before trying again \
                 (issue_show the item, or issue_search a new item's title; an answer with this \
                 store under earlier does not settle it, so ask again until none has it)"
            }
        })
    }
}
impl std::error::Error for Busy {}

/// Whether `error` is a change bd never answered, made or not.
pub(super) fn change_unknown(error: &anyhow::Error) -> bool {
    error
        .chain()
        .filter_map(|e| e.downcast_ref::<Busy>())
        .any(|busy| busy.does == Does::Change)
}

impl Default for Bd {
    fn default() -> Bd {
        Bd::new("bd")
    }
}

impl Bd {
    pub fn new(program: impl Into<String>) -> Bd {
        Bd {
            program: program.into(),
            timeout: TIMEOUT,
            patience: PATIENCE,
        }
    }

    /// Answers wait this long for a store that changed, for a test that
    /// lists what it just changed, however slow the machine.
    pub fn waited_for(self, patience: Duration) -> Bd {
        Bd { patience, ..self }
    }

    pub(super) fn patience(&self) -> Duration {
        self.patience
    }

    /// Gives up on a call after `timeout`, for a test that waits for it.
    pub fn giving_up_after(self, timeout: Duration) -> Bd {
        Bd { timeout, ..self }
    }

    /// Every Bead in the store, open and closed, as `bd list` prints them.
    pub async fn list(&self, folder: &str) -> Result<String> {
        self.run(folder, &["list", "--status", "all", "--limit", "0"])
            .await
    }

    pub async fn create(&self, folder: &str, request: &Create) -> Result<String> {
        let texts: Vec<String> = [
            ("acceptance", &request.acceptance),
            ("notes", &request.notes),
            ("design", &request.design),
        ]
        .into_iter()
        .filter_map(|(flag, text)| Some(format!("--{flag}={}", text.as_ref()?)))
        .collect();
        let mut args = vec!["create", &request.title, "--stdin", "-t", &request.kind];
        args.extend(texts.iter().map(String::as_str));
        // The description goes on stdin: a report has no length limit, and
        // a long one would not fit in a command's arguments.
        let output = self
            .run_with(
                folder,
                ahjo_node_kit::mcp::chat().as_deref(),
                &args,
                Some(request.description.as_bytes()),
                Does::Change,
            )
            .await?;
        let value: serde_json::Value =
            serde_json::from_str(&output).context("bd's answer is not JSON")?;
        Ok(value["id"]
            .as_str()
            .context("bd did not return an id")?
            .to_owned())
    }

    /// Runs a bd command that changes the store: `bd --json <args>`. A
    /// chat's change names the chat as who made it, not the node's user
    /// (AH135).
    pub async fn write(&self, folder: &str, args: &[String]) -> Result<String> {
        self.write_as(folder, ahjo_node_kit::mcp::chat().as_deref(), args)
            .await
    }

    /// Claims `id` for `claimant`, else for the chat that asks, else for the
    /// node's user. bd takes its actor for the claimant, so a claim for
    /// someone names them as who made it, a chat's too.
    pub async fn claim(&self, folder: &str, id: &str, claimant: Option<&str>) -> Result<String> {
        let chat = ahjo_node_kit::mcp::chat();
        let args = ["update", id, "--claim"].map(str::to_owned);
        self.write_as(folder, claimant.or(chat.as_deref()), &args)
            .await
    }

    async fn write_as(&self, folder: &str, actor: Option<&str>, args: &[String]) -> Result<String> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        self.run_with(folder, actor, &args, None, Does::Change)
            .await
    }

    /// The links that start at `from` or at `to`, as bd keeps them: each
    /// the Bead it starts at, the Bead it names, and bd's type for it.
    pub async fn links(&self, folder: &str, from: &str, to: &str) -> Result<Vec<Link>> {
        // Two ids, so bd answers with link records rather than Beads.
        let json = self.run(folder, &["dep", "list", from, to]).await?;
        serde_json::from_str(&json).context("bd's answer is not a list of links")
    }

    /// A Bead's comments in the order bd keeps them, oldest first.
    pub async fn comments(&self, folder: &str, id: &str) -> Result<Vec<Comment>> {
        let json = self.run(folder, &["comments", id]).await?;
        serde_json::from_str(&json).context("bd's answer is not a list of comments")
    }

    /// The prefix the store gives its Beads' ids.
    pub async fn prefix(&self, folder: &str) -> Result<String> {
        let json = self.run(folder, &["config", "get", "issue_prefix"]).await?;
        let value: serde_json::Value =
            serde_json::from_str(&json).context("bd's answer is not JSON")?;
        match value["value"].as_str() {
            Some(prefix) if !prefix.is_empty() => Ok(prefix.to_owned()),
            _ => bail!("the Beads store in {folder} has no issue prefix"),
        }
    }

    /// Runs `bd --json <args>` in `folder`, which must hold a store of its
    /// own: bd would otherwise find a parent folder's. The environment's
    /// store overrides are dropped for the same reason.
    async fn run(&self, folder: &str, args: &[&str]) -> Result<String> {
        self.run_with(folder, None, args, None, Does::Read).await
    }

    /// As [`Bd::run`], as `actor` and with `input` on bd's stdin when given.
    async fn run_with(
        &self,
        folder: &str,
        actor: Option<&str>,
        args: &[&str],
        input: Option<&[u8]>,
        does: Does,
    ) -> Result<String> {
        if !Path::new(folder).join(".beads").is_dir() {
            return Err(super::NoStore(format!("no Beads store in {folder}")).into());
        }
        let mut command = Command::new(&self.program);
        command
            .arg("--json")
            // Before the command, since a comment's text ends its flags.
            .args(actor.map(|actor| format!("--actor={actor}")))
            .args(args)
            .current_dir(folder)
            .env_remove("BEADS_DIR")
            .env_remove("BEADS_DB")
            .env_remove("BD_DB")
            .stdin(std::process::Stdio::null());
        let output = match input {
            Some(input) => {
                tokio::time::timeout(self.timeout, tree::output_with(&mut command, input)).await
            }
            None => tokio::time::timeout(self.timeout, tree::output(&mut command)).await,
        };
        let output = output
            .map_err(|_| Busy {
                folder: folder.to_owned(),
                waited: self.timeout,
                does,
            })?
            .with_context(|| format!("running {}", self.program))?;
        let stdout = String::from_utf8_lossy(&output.stdout);
        let trimmed = stdout.trim_start();
        if output.status.success() && (trimmed.starts_with('[') || trimmed.starts_with('{')) {
            return Ok(stdout.into_owned());
        }
        let stderr = String::from_utf8_lossy(&output.stderr);
        // bd follows some refusals with its usage text, which says nothing
        // about this call.
        let stderr = stderr.split("\nUsage:").next().unwrap_or_default();
        if !output.status.success() && !stderr.trim().is_empty() {
            bail!(
                "{}",
                stderr
                    .trim()
                    .strip_prefix("Error: ")
                    .unwrap_or(stderr.trim())
            );
        }
        let said = serde_json::from_str::<serde_json::Value>(trimmed)
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_owned));
        match said.or_else(|| {
            stderr
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .map(str::to_owned)
        }) {
            Some(line) => bail!("{}", line.strip_prefix("Error: ").unwrap_or(&line)),
            None => bail!("bd failed without saying why ({})", output.status),
        }
    }
}

/// One link as bd keeps it, on the Bead it starts at.
#[derive(Debug, serde::Deserialize)]
pub struct Link {
    pub issue_id: String,
    pub depends_on_id: String,
    #[serde(rename = "type")]
    pub kind: String,
}

/// One comment as `bd comments` gives it.
#[derive(Debug, serde::Deserialize)]
pub struct Comment {
    #[serde(default)]
    pub author: String,
    pub created_at: String,
    pub text: String,
}

pub use ahjo_issue_contract::issue_ref::store::marker;
