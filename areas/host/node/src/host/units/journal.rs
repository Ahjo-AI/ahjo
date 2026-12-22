//! A unit's journal: its latest lines, and the message ids systemd's
//! catalog gives each event of a unit's life, the one place they are
//! written down. Lines are found by these ids, never by their words.

use ahjo_host_contract::LogLine;

use super::{Manager, SYSTEMCTL, call, read};

/// The most log lines one read gives back.
pub const LOG_MOST: usize = 200;

/// The journal's message ids for a unit's life (systemd's catalog).
pub mod message {
    /// `Starting …`: a start job began.
    pub const STARTING: &str = "7d4958e842da4a758f6c1cdc7b36dcc5";
    /// A job ended well: `Finished …`, `Started …`, `Stopped …`.
    pub const JOB_DONE: &str = "39f53479d3a045ac8e11786248231fbf";
    /// `Failed to start …`: a job ended badly.
    pub const JOB_FAILED: &str = "be02cf6855d2428ba40df7e9d022f03d";
    /// `Main process exited, code=…, status=…`.
    pub const EXITED: &str = "98e322203f7a4ed290d09fe03c09fe15";
    /// `Failed with result '…'`: the unit failed, with `UNIT_RESULT`.
    pub const FAILED: &str = "d9b373ed55a64feb8242e02dbe79a49c";
    /// `Deactivated successfully`.
    pub const DEACTIVATED: &str = "7ad2d189f7e94e70a38c781354912448";
    /// `Consumed … CPU time`: the resources line logged as the unit goes
    /// inactive.
    pub const CONSUMED: &str = "ae8f7b866b0347b9af31fe1c80b127c0";
    /// `Scheduled restart job, restart counter is at N`: systemd restarts
    /// the unit on its own (`Restart=`), with `N_RESTARTS`.
    pub const RESTART: &str = "5eb03494b6584870a536b337290809b3";
    /// systemd stopped the unit on request.
    pub const STOPPED: &str = "9d1aaa27d60140bd96365438aad20286";
    /// A process of the unit was killed by the kernel's OOM killer.
    pub const KERNEL_OOM: &str = "fe6faa94e7774663a0da52717891d8ef";
    /// systemd-oomd killed processes in the unit, `N_PROCESSES`.
    pub const OOMD: &str = "d989611b15e44c9dbf31e3c81256e4ed";
}

/// The last `lines` lines `unit` of `manager` logged, oldest first; with
/// `invocation`, only those of that one activation: what its processes
/// wrote and what systemd said of it.
pub async fn log(
    manager: &Manager,
    unit: &str,
    lines: usize,
    invocation: Option<&str>,
) -> Result<Vec<LogLine>, String> {
    let n = lines.min(LOG_MOST).to_string();
    let mut args = vec!["-n", n.as_str(), "-o", "json", "--no-pager", "-q"];
    // Each match names the unit as well, so an id of another unit's
    // activation gives nothing.
    let matches = invocation.map(|id| {
        let (process, unit_field, id_field) = match manager {
            Manager::System => ("_SYSTEMD_UNIT", "UNIT", "INVOCATION_ID"),
            Manager::Own | Manager::User(_) => {
                ("_SYSTEMD_USER_UNIT", "USER_UNIT", "USER_INVOCATION_ID")
            }
        };
        [
            format!("{process}={unit}"),
            format!("_SYSTEMD_INVOCATION_ID={id}"),
            "+".into(),
            format!("{unit_field}={unit}"),
            format!("{id_field}={id}"),
        ]
    });
    match &matches {
        None => args.extend(["-u", unit]),
        Some(matches) => {
            // Said, as without it a user who may not read the system's
            // journal is shown nothing as if there were nothing.
            if matches!(manager, Manager::System) {
                args.push("--system");
            }
            args.extend(matches.iter().map(String::as_str));
        }
    }
    let c = call(manager, "journalctl", &args)?;
    let (out, _) = read(c, "journalctl", SYSTEMCTL).await?;
    Ok(out.lines().filter_map(journal_line).collect())
}

/// One `journalctl -o json` entry: its time, message and priority. A
/// message journald keeps as bytes is read as text. A line is an error at
/// priority `err` or worse, or when it says so itself: most services write
/// their errors to standard output, which journald keeps at `info`.
pub fn journal_line(json: &str) -> Option<LogLine> {
    let entry: serde_json::Value = serde_json::from_str(json).ok()?;
    let at = entry["__REALTIME_TIMESTAMP"]
        .as_str()?
        .parse::<u64>()
        .ok()?
        / 1000;
    let text = match &entry["MESSAGE"] {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Array(bytes) => {
            let bytes: Vec<u8> = bytes
                .iter()
                .filter_map(|b| b.as_u64())
                .map(|b| b as u8)
                .collect();
            String::from_utf8_lossy(&bytes).into_owned()
        }
        _ => return None,
    };
    let priority = entry["PRIORITY"]
        .as_str()
        .and_then(|p| p.parse::<u8>().ok());
    let text = text.trim_end().to_owned();
    Some(LogLine {
        at,
        error: priority.is_some_and(|p| p <= 3) || reads_as_error(&text),
        text,
    })
}

/// A line that names itself an error: its first word (after any time or
/// bracket a logger puts first) is error, fatal, panic or critical, or it
/// starts a Python traceback or a Rust panic.
fn reads_as_error(text: &str) -> bool {
    const WORDS: [&str; 7] = [
        "error",
        "err",
        "fatal",
        "panic",
        "critical",
        "crit",
        "exception",
    ];
    if text.starts_with("Traceback (most recent call last)") || text.contains("panicked at") {
        return true;
    }
    text.split(|c: char| c.is_whitespace() || matches!(c, '[' | ']' | ':' | '|' | '='))
        .filter(|w| !w.is_empty() && !w.starts_with(|c: char| c.is_ascii_digit()))
        .take(3)
        .any(|w| WORDS.contains(&w.to_ascii_lowercase().as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_journal_entries_as_text_bytes_or_not_at_all() {
        let line = journal_line(
            r#"{"__REALTIME_TIMESTAMP":"1700000000123456","MESSAGE":"listening on :80  ","PRIORITY":"6"}"#,
        )
        .unwrap();
        assert_eq!(
            (line.at, line.text.as_str(), line.error),
            (1_700_000_000_123, "listening on :80", false)
        );
        let bytes =
            journal_line(r#"{"__REALTIME_TIMESTAMP":"1000","MESSAGE":[104,105],"PRIORITY":"3"}"#)
                .unwrap();
        assert_eq!((bytes.text.as_str(), bytes.error), ("hi", true));
        assert_eq!(
            journal_line(r#"{"__REALTIME_TIMESTAMP":"1000","MESSAGE":null}"#),
            None
        );
        assert_eq!(journal_line("not json"), None);
    }

    #[test]
    fn a_line_that_says_it_is_an_error_is_one_at_any_priority() {
        let at = |m: &str| {
            journal_line(&format!(
                r#"{{"__REALTIME_TIMESTAMP":"1000","MESSAGE":"{m}","PRIORITY":"6"}}"#
            ))
            .unwrap()
            .error
        };
        assert!(at("error: upstream timed out after 30 s"));
        assert!(at("2026-11-17 10:00:01 [ERROR] db: refused"));
        assert!(at("level=error msg=refused"));
        assert!(at("Traceback (most recent call last):"));
        assert!(at("thread 'main' panicked at src/main.rs:3:5"));
        assert!(!at("tick 3: queue empty"));
        assert!(!at("retrying after 0 errors"));
        assert!(!at("GET /errors 200"));
    }
}
