//! Text too long to paste goes as a file: every delivery into a pane (the
//! app's Send, `session send`, `session reply`, a launch's brief, and what
//! other areas deliver through [`ahjo_term::Sessions`]) passes through
//! [`LongSends::pasted`]. Text over the threshold is written to a file of its
//! own in the node's `sends` folder (a drop, [`ahjo_node_kit::drops`]: named
//! by the time and a random id, readable by the pane's user alone), and one
//! line naming that file, its size and its lines is pasted instead, worded
//! for the agent reading it, after the line saying who sent it when the
//! text starts with one ([`ahjo_node_kit::from`]).
//!
//! Each long send written sweeps away those written more than
//! `keep_sends_days` ago (7 unless `[terminals]` says otherwise), so the
//! folder holds about a week's: no timer, and nothing at all while nothing
//! long is sent. A sweep that fails is logged and the send goes on.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ahjo_node_kit::drops::Drops;
use anyhow::{Context, Result};

/// The file each long send is written to, in its folder.
const FILE: &str = "message.txt";

pub struct LongSends {
    drops: Arc<Drops>,
    /// Text longer than this many bytes goes as a file, unless the sender
    /// says otherwise.
    above: usize,
    /// Files written longer ago than this go at the next long send.
    keep: Duration,
}

/// How many days a long send's file is kept unless `[terminals]
/// keep_sends_days` says otherwise.
pub const KEEP_SENDS_DAYS: u32 = 7;

impl LongSends {
    /// Long sends written under `dir`, for the service user and `users`,
    /// above `above_kib` KiB unless a sender says otherwise, each kept
    /// `keep_days` days.
    pub fn new(dir: PathBuf, users: Vec<String>, above_kib: u32, keep_days: u32) -> LongSends {
        LongSends {
            drops: Arc::new(Drops::new(dir, users)),
            above: kib(above_kib),
            keep: Duration::from_secs(u64::from(keep_days.max(1)) * 24 * 60 * 60),
        }
    }

    /// The bytes above which a text goes as a file.
    pub fn above(&self) -> usize {
        self.above
    }

    /// What is pasted for `text` into a pane of `user`'s server (empty for
    /// the service user's own): the text itself, or, when it is longer than
    /// `above` bytes (the node's threshold when `None`), the line naming the
    /// file it was written to.
    pub async fn pasted(&self, text: String, user: &str, above: Option<usize>) -> Result<String> {
        if text.len() <= above.unwrap_or(self.above) {
            return Ok(text);
        }
        let (bytes, lines) = (text.len(), text.lines().count());
        // The line saying who sent it stays the first thing the pane shows.
        let from = ahjo_node_kit::from::split(&text).map(|(line, _)| format!("{line}\n"));
        // One that goes behind words already there keeps its distance from them.
        let apart = &text[..text.len() - text.trim_start_matches('\n').len()];
        let from = from.unwrap_or_else(|| apart.to_owned());
        let (drops, user) = (self.drops.clone(), user.to_owned());
        let keep = self.keep;
        let path = tokio::task::spawn_blocking(move || {
            let path = drops.write(FILE, &user, text.as_bytes());
            // The send it rides on goes on whatever became of the sweep.
            if let Err(e) = drops.sweep(keep) {
                eprintln!("ahjo: old long sends were not removed: {e:#}");
            }
            path
        })
        .await
        .context("writing a long send")?
        .context("writing a long send to a file")?;
        Ok(format!("{from}{}", pointer(&path, bytes, lines)))
    }
}

/// `n` KiB in bytes; at least one KiB.
pub fn kib(n: u32) -> usize {
    n.max(1) as usize * 1024
}

/// The line pasted in place of a text of `bytes` and `lines`, which is in
/// the file at `path`.
fn pointer(path: &std::path::Path, bytes: usize, lines: usize) -> String {
    let size = bytes as f64 / 1024.;
    format!(
        "This message is too long to paste ({size:.1} KiB, {lines} {}), so it is in a file: \
         read {} whole and act on it as the message.",
        if lines == 1 { "line" } else { "lines" },
        path.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A long send sweeps away the long sends written over the kept days
    /// ago, from the folder itself, and leaves the newer ones, the one it
    /// wrote and anything that is no long send.
    #[tokio::test]
    async fn a_long_send_sweeps_away_those_older_than_kept() {
        let dir = std::env::temp_dir().join(format!("ahjo-long-sends-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let day = 24 * 60 * 60;
        let ago = |secs: i64| {
            let at = jiff::Timestamp::now() - jiff::SignedDuration::from_secs(secs);
            let folder = dir.join(format!("{}-0123abcd", at.strftime("%Y%m%dT%H%M%SZ")));
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join(FILE), "an old send").unwrap();
            folder
        };
        let old = ago(8 * day);
        let recent = ago(6 * day);
        let other = dir.join("notes");
        std::fs::create_dir_all(&other).unwrap();
        let sends = LongSends::new(dir.clone(), vec![], 1, KEEP_SENDS_DAYS);
        let short = sends.pasted("short".into(), "", None).await.unwrap();
        assert_eq!(short, "short");
        assert!(
            old.exists(),
            "a short send writes nothing and sweeps nothing"
        );
        let line = sends.pasted("x".repeat(2048), "", None).await.unwrap();
        let apart = format!("\n\n{}", "x".repeat(2048));
        let apart = sends.pasted(apart, "", None).await.unwrap();
        assert!(apart.starts_with("\n\n") && !apart.starts_with("\n\n\n"));
        assert!(!old.exists(), "eight days old: removed");
        assert!(recent.exists(), "six days old: kept");
        assert!(other.exists(), "no long send's folder: kept");
        let written = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path().join(FILE))
            .find(|p| line.contains(&*p.to_string_lossy()))
            .expect("the line names the file just written");
        assert_eq!(std::fs::read_to_string(written).unwrap(), "x".repeat(2048));
        let stamped = format!("[from lead ($1) · claude-code]\n{}", "y".repeat(2048));
        let line = sends.pasted(stamped, "", None).await.unwrap();
        let (from, pointer) = line.split_once('\n').unwrap();
        assert_eq!(
            from, "[from lead ($1) · claude-code]",
            "the sender comes first"
        );
        assert!(pointer.starts_with("This message is too long"), "{line}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
