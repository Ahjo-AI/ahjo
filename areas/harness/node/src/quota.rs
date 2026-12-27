//! Reads each harness's quota from the harness's own sources, only when
//! asked: Claude and OpenAI from their accounts’ usage, Codex from the newest
//! `rate_limits` its sessions wrote, agy from `agy-account list --json`,
//! which itself decides when an account is asked again, and Grok from
//! `grok usage --json`. Nothing here runs on a timer.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use ahjo_harness_contract::quota::{Account, Quota, Quotas, Window};
use futures_util::future::join_all;
use serde::Deserialize;
use serde_json::Value;
use time::OffsetDateTime;
use time::format_description::well_known::{Rfc2822, Rfc3339};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};

use crate::home::Home;
use crate::run;

/// Supported plan sources, including opt-in live OpenAI usage.
pub const SOURCES: [&str; 5] = ["claude", "openai", "agy", "codex", "grok"];
pub const DEFAULT: [&str; 4] = ["claude", "codex", "agy", "grok"];

/// Claude's account usage, as Claude Code's `/usage` reads it.
const CLAUDE_USAGE: &str = "https://api.anthropic.com/api/oauth/usage";
const USAGE_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a plan rests after a 429 that names no time, in seconds.
const REST: i64 = 5 * 60;
/// agy-account asks at most one account a call, for up to a minute, and may
/// first wait for another caller's check.
const AGY_TIMEOUT: Duration = Duration::from_secs(150);
/// Grok answers in about four seconds.
const GROK_TIMEOUT: Duration = Duration::from_secs(30);
/// How much of a Codex session's end is searched for its last reading.
const CODEX_TAIL: u64 = 1 << 20;

/// The [`DEFAULT`] harnesses this machine has: one whose program is not on
/// the executable path is left out, so a machine without it shows no row.
pub fn installed(home: &Home) -> Vec<String> {
    let program = |harness: &str| match harness {
        "agy" => "agy-account".to_owned(),
        other => other.to_owned(),
    };
    (DEFAULT.iter())
        .filter(|harness| home.which(&program(harness)).is_some())
        .map(|harness| (*harness).to_owned())
        .collect()
}

/// A plan whose usage its account tells.
struct Plan {
    name: &'static str,
    /// The program that renews its sign-in.
    program: &'static str,
    /// How a person signs in anew.
    sign_in: &'static str,
}

const CLAUDE: Plan = Plan {
    name: "Claude",
    program: "claude",
    sign_in: "start claude and run /login",
};
const OPENAI: Plan = Plan {
    name: "OpenAI",
    program: "codex",
    sign_in: "run codex login",
};

/// The plans that said they were asked too often (429), each with the Unix
/// second until which only a person's own press asks it again.
#[derive(Default)]
pub struct Rests(Mutex<HashMap<&'static str, i64>>);

impl Rests {
    fn until(&self, plan: &Plan) -> Option<i64> {
        self.lock().get(plan.name).copied()
    }

    fn set(&self, plan: &Plan, until: i64) {
        self.lock().insert(plan.name, until);
    }

    fn end(&self, plan: &Plan) {
        self.lock().remove(plan.name);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<&'static str, i64>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// `harnesses` by name alone, for an app to ask for each on its own.
pub fn names(harnesses: &[String]) -> Quotas {
    let named = harnesses.iter().map(|harness| Quota {
        harness: harness.clone(),
        ..Quota::default()
    });
    Quotas {
        harnesses: named.collect(),
    }
}

/// `pressed` by a person, who may ask a plan that rests.
pub async fn read(
    home: &Home,
    harnesses: &[String],
    fresh: bool,
    pressed: bool,
    rests: &Rests,
) -> Quotas {
    // At the same time: agy can take a minute, and the others seconds.
    let reads = harnesses.iter().map(|harness| async move {
        let quota = match harness.as_str() {
            "claude" => claude(home, pressed, rests).await,
            "codex" => codex(home, now()).await,
            "openai" => openai(home, pressed, rests).await,
            "agy" => agy(home, fresh).await,
            "grok" => grok(home).await,
            other => Err(format!("no quota source for {other}")),
        };
        let mut quota = quota.unwrap_or_else(|error| Quota {
            error: Some(ahjo_core::plain(&error)),
            ..Quota::default()
        });
        quota.harness = harness.clone();
        quota
    });
    Quotas {
        harnesses: join_all(reads).await,
    }
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn rfc3339(text: &str) -> Option<i64> {
    OffsetDateTime::parse(text, &Rfc3339)
        .ok()
        .map(OffsetDateTime::unix_timestamp)
}

/// A window from the percent used, as Claude and Codex give it.
fn used(percent: f64, resets_at: Option<i64>) -> Window {
    Window {
        left: (100.0 - percent).clamp(0.0, 100.0),
        resets_at,
    }
}

async fn claude(home: &Home, pressed: bool, rests: &Rests) -> Result<Quota, String> {
    let credentials = home.dir.join(".claude").join(".credentials.json");
    let text = tokio::fs::read_to_string(&credentials)
        .await
        .map_err(|e| no_sign_in(home, &CLAUDE, &credentials, &e))?;
    let token = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| {
            v["claudeAiOauth"]["accessToken"]
                .as_str()
                .map(str::to_owned)
        })
        .ok_or_else(|| not_a_sign_in(home, &CLAUDE, &credentials))?;
    let body = usage(
        home,
        &CLAUDE,
        (CLAUDE_USAGE, "anthropic-beta: oauth-2025-04-20"),
        &token,
        pressed,
        rests,
    )
    .await?;
    claude_usage(&body, now())
}

/// The same plan windows as the signed-in OpenAI client, without launching a session.
async fn openai(home: &Home, pressed: bool, rests: &Rests) -> Result<Quota, String> {
    #[derive(Deserialize)]
    struct SignIn {
        tokens: Tokens,
    }
    #[derive(Deserialize)]
    struct Tokens {
        access_token: String,
        account_id: String,
    }
    let file = home.dir.join(".codex").join("auth.json");
    let bytes = tokio::fs::read(&file)
        .await
        .map_err(|e| no_sign_in(home, &OPENAI, &file, &e))?;
    let sign_in: SignIn =
        serde_json::from_slice(&bytes).map_err(|_| not_a_sign_in(home, &OPENAI, &file))?;
    let body = usage(
        home,
        &OPENAI,
        (
            "https://chatgpt.com/backend-api/wham/usage",
            &format!("ChatGPT-Account-Id: {}", sign_in.tokens.account_id),
        ),
        &sign_in.tokens.access_token,
        pressed,
        rests,
    )
    .await?;
    openai_usage(&body, now())
}

fn openai_usage(body: &str, at: i64) -> Result<Quota, String> {
    #[derive(Deserialize)]
    struct Limits {
        rate_limit: Windows,
    }
    #[derive(Deserialize)]
    struct Windows {
        primary_window: Option<Limit>,
        secondary_window: Option<Limit>,
    }
    #[derive(Deserialize)]
    struct Limit {
        used_percent: f64,
        limit_window_seconds: u64,
        reset_at: Option<i64>,
    }
    let limits: Limits = serde_json::from_str(body).map_err(|_| "OpenAI's usage did not read")?;
    let windows = limits.rate_limit;
    let mut quota = Quota {
        read_at: Some(at),
        ..Quota::default()
    };
    for limit in [windows.primary_window, windows.secondary_window]
        .into_iter()
        .flatten()
    {
        let window = Some(used(limit.used_percent, limit.reset_at));
        match limit.limit_window_seconds {
            604800 => quota.week = window,
            18000 => quota.five_hours = window,
            _ => (),
        }
    }
    if quota.week.is_none() && quota.five_hours.is_none() {
        return Err("OpenAI's usage has no weekly or five-hour window".into());
    }
    Ok(quota)
}

fn no_sign_in(home: &Home, plan: &Plan, file: &Path, e: &std::io::Error) -> String {
    let (name, file) = (plan.name, home.show(file));
    format!("no {name} sign-in at {file}: {e}; {}", plan.sign_in)
}

fn not_a_sign_in(home: &Home, plan: &Plan, file: &Path) -> String {
    let (name, file) = (plan.name, home.show(file));
    format!("{file} holds no {name} plan sign-in; {}", plan.sign_in)
}

/// The body of a plan's usage, asked of `url` with the header `extra`. A
/// plan that rests is asked only when a person `pressed`.
async fn usage(
    home: &Home,
    plan: &Plan,
    (url, extra): (&str, &str),
    token: &str,
    pressed: bool,
    rests: &Rests,
) -> Result<String, String> {
    let at = now();
    if let Some(until) = rests.until(plan).filter(|until| *until > at && !pressed) {
        return Err(too_often(plan, until - at));
    }
    let curl = home
        .which("curl")
        .ok_or_else(|| "curl is not installed".to_string())?;
    if token.is_empty()
        || [token, extra]
            .iter()
            .any(|s| s.contains(['\n', '\r', '"', '\\']))
    {
        return Err(format!(
            "the {} sign-in cannot be used: its token is empty, or it holds a quote, \
             a backslash or a line break; {}",
            plan.name, plan.sign_in
        ));
    }
    // Credentials travel only on stdin, not in the process list.
    let config = format!(
        "url = \"{url}\"\nheader = \"Authorization: Bearer {token}\"\nheader = \"{extra}\"\n"
    );
    let mut command = run::command(home, &curl);
    command
        .args(["--disable", "--silent", "--show-error"])
        .args([
            "--write-out",
            "\\n%{http_code} %header{retry-after}",
            "--config",
            "-",
        ])
        .stdin(Stdio::piped());
    let mut child = command.spawn().map_err(|e| format!("curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(config.as_bytes())
            .await
            .map_err(|e| format!("curl: {e}"))?;
    }
    let output = tokio::time::timeout(USAGE_TIMEOUT, child.wait_with_output())
        .await
        .map_err(|_| "Usage request did not answer in 20 s".to_string())?
        .map_err(|e| format!("curl: {e}"))?;
    let body = String::from_utf8_lossy(&output.stdout);
    if !output.status.success() {
        return Err(format!(
            "curl failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    answered(plan, &body, now(), rests)
}

/// The body of an answer that ends in its HTTP status and what it says of
/// `Retry-After`. A refusal says what to do and nothing of the body, which
/// can be a whole web page; a 429 also puts the plan to rest.
fn answered(plan: &Plan, answer: &str, at: i64, rests: &Rests) -> Result<String, String> {
    let name = plan.name;
    let (body, end) = answer.rsplit_once('\n').unwrap_or(("", answer));
    let (status, after) = end.split_once(' ').unwrap_or((end, ""));
    match status.trim() {
        "200" => {
            rests.end(plan);
            Ok(body.to_owned())
        }
        "401" => Err(format!(
            "the {name} sign-in has expired; start {} to renew it",
            plan.program
        )),
        "403" => Err(format!("{name} refused to say its usage (403)")),
        "429" => {
            let rest = retry_after(after, at).unwrap_or(REST);
            rests.set(plan, at.saturating_add(rest));
            Err(too_often(plan, rest))
        }
        other => Err(format!("{name}'s usage did not answer ({other})")),
    }
}

/// The seconds a `Retry-After` asks to wait, given as such or as a date. None
/// when it names no time ahead, and from a curl too old to say the header.
fn retry_after(said: &str, at: i64) -> Option<i64> {
    let said = said.trim();
    let date = || OffsetDateTime::parse(said, &Rfc2822).ok();
    let seconds =
        (said.parse::<i64>().ok()).or_else(|| Some(date()?.unix_timestamp().saturating_sub(at)))?;
    (seconds > 0).then_some(seconds)
}

fn too_often(plan: &Plan, seconds: i64) -> String {
    let minutes = seconds.saturating_add(59) / 60;
    format!(
        "{} was asked too often; try again in {minutes} min",
        plan.name
    )
}

fn claude_usage(body: &str, now: i64) -> Result<Quota, String> {
    #[derive(Deserialize)]
    struct Used {
        utilization: f64,
        resets_at: Option<String>,
    }
    #[derive(Deserialize)]
    struct Usage {
        five_hour: Option<Used>,
        seven_day: Option<Used>,
    }
    let usage: Usage =
        serde_json::from_str(body).map_err(|_| "Claude's usage did not read".to_string())?;
    let window = |u: Used| used(u.utilization, u.resets_at.as_deref().and_then(rfc3339));
    if usage.seven_day.is_none() && usage.five_hour.is_none() {
        return Err("Claude's usage has no weekly or five-hour window".into());
    }
    Ok(Quota {
        week: usage.seven_day.map(window),
        five_hours: usage.five_hour.map(window),
        read_at: Some(now),
        ..Quota::default()
    })
}

/// The newest reading any Codex session wrote. A window whose reset has
/// passed since is full again.
async fn codex(home: &Home, now: i64) -> Result<Quota, String> {
    let sessions = home.dir.join(".codex").join("sessions");
    let file = newest_session(&sessions)
        .await
        .ok_or_else(|| format!("no Codex conversation in {}", home.show(&sessions)))?;
    let tail = read_tail(&file)
        .await
        .map_err(|e| format!("{}: {e}", home.show(&file)))?;
    let line = tail
        .lines()
        .rev()
        .filter(|line| line.contains("\"rate_limits\""))
        .find_map(|line| {
            let v: Value = serde_json::from_str(line).ok()?;
            v["payload"]["rate_limits"].is_object().then_some(v)
        })
        .ok_or_else(|| "Codex's newest session holds no quota reading".to_string())?;
    let limits = &line["payload"]["rate_limits"];
    let mut quota = Quota {
        read_at: line["timestamp"].as_str().and_then(rfc3339),
        ..Quota::default()
    };
    for key in ["primary", "secondary"] {
        let w = &limits[key];
        let (Some(percent), Some(minutes)) =
            (w["used_percent"].as_f64(), w["window_minutes"].as_i64())
        else {
            continue;
        };
        let resets_at = w["resets_at"].as_i64();
        let window = if resets_at.is_some_and(|at| at <= now) {
            Window {
                left: 100.0,
                resets_at: None,
            }
        } else {
            used(percent, resets_at)
        };
        if minutes >= 24 * 60 {
            quota.week = Some(window);
        } else {
            quota.five_hours = Some(window);
        }
    }
    Ok(quota)
}

/// The session file written last, in the two newest day folders
/// (`sessions/<year>/<month>/<day>/*.jsonl`).
async fn newest_session(root: &Path) -> Option<PathBuf> {
    let mut days = Vec::new();
    for year in sorted_dirs(root).await.into_iter().rev() {
        for month in sorted_dirs(&year).await.into_iter().rev() {
            for day in sorted_dirs(&month).await.into_iter().rev() {
                days.push(day);
                if days.len() == 2 {
                    break;
                }
            }
            if days.len() == 2 {
                break;
            }
        }
        if days.len() == 2 {
            break;
        }
    }
    let mut newest: Option<(SystemTime, PathBuf)> = None;
    for day in days {
        let Ok(mut entries) = tokio::fs::read_dir(&day).await else {
            continue;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            if path.extension().is_none_or(|e| e != "jsonl") {
                continue;
            }
            let Ok(modified) = entry.metadata().await.and_then(|m| m.modified()) else {
                continue;
            };
            if newest.as_ref().is_none_or(|(at, _)| modified > *at) {
                newest = Some((modified, path));
            }
        }
    }
    newest.map(|(_, path)| path)
}

async fn sorted_dirs(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Ok(mut entries) = tokio::fs::read_dir(dir).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            if entry.file_type().await.is_ok_and(|t| t.is_dir()) {
                out.push(entry.path());
            }
        }
    }
    out.sort();
    out
}

async fn read_tail(file: &Path) -> std::io::Result<String> {
    let mut f = tokio::fs::File::open(file).await?;
    let len = f.metadata().await?.len();
    let start = len.saturating_sub(CODEX_TAIL);
    f.seek(std::io::SeekFrom::Start(start)).await?;
    let mut bytes = Vec::new();
    f.read_to_end(&mut bytes).await?;
    let text = String::from_utf8_lossy(&bytes);
    // A tail cut mid-line starts at the next whole line.
    Ok(if start > 0 {
        text.split_once('\n')
            .map_or("", |(_, rest)| rest)
            .to_owned()
    } else {
        text.into_owned()
    })
}

async fn agy(home: &Home, fresh: bool) -> Result<Quota, String> {
    let program = home
        .which("agy-account")
        .ok_or_else(|| "agy-account is not installed".to_string())?;
    let mut command = run::command(home, &program);
    command.args(["list", "--json"]);
    if fresh {
        command.arg("--fresh");
    }
    let output = tokio::time::timeout(AGY_TIMEOUT, command.output())
        .await
        .map_err(|_| format!("agy-account did not answer in {} s", AGY_TIMEOUT.as_secs()))?
        .map_err(|e| format!("agy-account: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "agy-account: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    agy_accounts(&String::from_utf8_lossy(&output.stdout))
}

fn agy_accounts(json: &str) -> Result<Quota, String> {
    #[derive(Deserialize)]
    struct Listed {
        name: String,
        left: Option<f64>,
        reset: Option<String>,
        at: Option<f64>,
        #[serde(rename = "for")]
        kept_for: Option<String>,
        error: Option<String>,
    }
    #[derive(Deserialize)]
    struct List {
        accounts: Vec<Listed>,
    }
    let list: List =
        serde_json::from_str(json).map_err(|e| format!("agy-account's list did not read: {e}"))?;
    let mut quota = Quota::default();
    let (mut sum, mut counted, mut first_reset, mut oldest) = (0.0, 0, None::<i64>, None::<i64>);
    for listed in list.accounts {
        let week = listed.left.map(|left| Window {
            left,
            resets_at: listed.reset.as_deref().and_then(rfc3339),
        });
        if let (Some(w), None) = (week, &listed.kept_for) {
            sum += w.left;
            counted += 1;
            if let Some(at) = w.resets_at {
                first_reset = Some(first_reset.map_or(at, |r| r.min(at)));
            }
            // A spent account is not asked again before it fills, and says
            // nothing of how old the others' readings are.
            let spent = w.left <= 0. && w.resets_at.is_some_and(|at| at > now());
            if let (Some(at), false) = (listed.at, spent) {
                let at = at as i64;
                oldest = Some(oldest.map_or(at, |o| o.min(at)));
            }
        }
        quota.accounts.push(Account {
            name: listed.name,
            week,
            read_at: listed.at.map(|at| at as i64),
            kept_for: listed.kept_for,
            error: listed.error,
        });
    }
    if counted == 0 {
        return Err("no agy account answered with its quota".into());
    }
    quota.week = Some(Window {
        left: sum / counted as f64,
        resets_at: first_reset,
    });
    quota.read_at = oldest;
    Ok(quota)
}

async fn grok(home: &Home) -> Result<Quota, String> {
    let program = home
        .which("grok")
        .ok_or_else(|| "grok is not installed".to_string())?;
    let mut command = run::command(home, &program);
    command.args(["usage", "--json"]).current_dir(&home.dir);
    let output = tokio::time::timeout(GROK_TIMEOUT, command.output())
        .await
        .map_err(|_| format!("grok did not answer in {} s", GROK_TIMEOUT.as_secs()))?
        .map_err(|e| format!("grok: {e}"))?;
    if !output.status.success() {
        let why = String::from_utf8_lossy(&output.stderr);
        return Err(format!("grok: {}", why.trim()));
    }
    grok_usage(&String::from_utf8_lossy(&output.stdout), now())
}

/// The plan's week from what `grok usage --json` prints. An answer in parts,
/// or of another period, is no reading of the week.
fn grok_usage(answer: &str, at: i64) -> Result<Quota, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Usage {
        status: String,
        period: Option<String>,
        used_percent: Option<f64>,
        resets_at: Option<String>,
        partial_failure: Option<Value>,
    }
    let usage: Usage =
        serde_json::from_str(answer).map_err(|e| format!("grok's usage did not read: {e}"))?;
    if usage.status != "ok" {
        return Err(format!("grok gave no usage: {}", usage.status));
    }
    if let Some(part) = usage.partial_failure {
        return Err(format!("grok gave only part of its usage: {part}"));
    }
    match (usage.period.as_deref(), usage.used_percent) {
        (Some("weekly"), Some(percent)) => Ok(Quota {
            week: Some(used(percent, usage.resets_at.as_deref().and_then(rfc3339))),
            read_at: Some(at),
            ..Quota::default()
        }),
        (period, _) => Err(format!(
            "grok gave no weekly usage (period: {})",
            period.unwrap_or("none")
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh machine has none of them, and its rail shows no row
    /// (ahjo-cg9w).
    #[cfg(unix)]
    #[test]
    fn only_the_harnesses_on_the_path_are_read_by_default() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ahjo-quota-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let home = Home {
            dir: dir.clone(),
            path: vec![dir.clone()],
        };
        assert!(installed(&home).is_empty());
        for program in ["codex", "agy-account"] {
            let file = dir.join(program);
            std::fs::write(&file, "").unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        assert_eq!(installed(&home), ["codex", "agy"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn claude_says_what_is_used_and_the_quota_is_what_is_left() {
        let quota = claude_usage(
            r#"{"five_hour":{"utilization":4.0,"resets_at":"2026-12-01T22:29:59.830988+00:00"},
                "seven_day":{"utilization":92.0,"resets_at":"2026-12-02T16:59:59+00:00"},"other":null}"#,
            7,
        )
        .unwrap();
        assert_eq!(quota.week.unwrap().left, 8.0);
        assert_eq!(quota.week.unwrap().resets_at, Some(1_796_230_799));
        assert_eq!(quota.five_hours.unwrap().left, 96.0);
        assert_eq!(quota.read_at, Some(7));
    }

    #[test]
    fn a_refusal_says_what_to_do_and_nothing_of_the_page_it_came_with() {
        let rests = Rests::default();
        let answered = |answer: &str| answered(&CLAUDE, answer, 0, &rests);
        assert_eq!(answered("{}\n\n200 ").unwrap(), "{}\n");
        for (status, says) in [
            ("401", "start claude to renew"),
            ("403", "refused"),
            ("429", "asked too often"),
            ("502", "(502)"),
        ] {
            let page = format!("<html>\nsecret page\n</html>\n{status}");
            let error = answered(&page).unwrap_err();
            assert!(error.contains(says), "{error}");
            assert!(!error.contains("html"), "{error}");
        }
    }

    #[test]
    fn a_429_rests_its_plan_as_long_as_it_says() {
        const AT: i64 = 1_796_230_799; // Wed, 02 Dec 2026 16:59:59 GMT
        for (said, rest) in [
            ("429 1800", 1800),
            ("429 Wed, 02 Dec 2026 17:09:59 GMT", 600),
            ("429 ", REST),
            ("429", REST),
            ("429 0", REST),
            ("429 Wed, 02 Dec 2026 16:00:00 GMT", REST),
            ("429 %header{retry-after}", REST),
        ] {
            let rests = Rests::default();
            let error = answered(&CLAUDE, &format!("{{}}\n{said}"), AT, &rests).unwrap_err();
            assert_eq!(rests.until(&CLAUDE), Some(AT + rest), "{said}");
            assert!(error.ends_with(&format!("in {} min", rest / 60)), "{error}");
            assert_eq!(rests.until(&OPENAI), None, "another plan is not held");
            answered(&CLAUDE, "{}\n200 ", AT, &rests).unwrap();
            assert_eq!(rests.until(&CLAUDE), None, "an answer ends the rest");
        }
    }

    #[test]
    fn one_window_alone_is_a_reading_and_none_is_not() {
        let openai = |windows: &str| openai_usage(&format!(r#"{{"rate_limit":{windows}}}"#), 0);
        let five = openai(
            r#"{"primary_window":{"limit_window_seconds":18000,"used_percent":18},
                "secondary_window":{"limit_window_seconds":60,"used_percent":99}}"#,
        )
        .unwrap();
        assert_eq!(five.five_hours.unwrap().left, 82.0);
        assert!(five.week.is_none(), "a window of another length is not one");
        assert!(openai(r#"{"primary_window":null}"#).is_err());
        assert!(openai_usage("<html>", 0).is_err());
        let claude = claude_usage(r#"{"five_hour":{"utilization":40.0}}"#, 0).unwrap();
        assert_eq!(claude.five_hours.unwrap().left, 60.0);
        assert!(claude_usage(r#"{"error":{}}"#, 0).is_err());
    }

    #[test]
    fn agy_counts_every_account_but_one_kept_for_another_use() {
        let quota = agy_accounts(
            r#"{"accounts":[
              {"name":"main","left":51,"reset":"2026-12-08T11:36:24Z","at":100.5},
              {"name":"tavern","left":50,"reset":"2026-12-08T12:42:51Z","at":90,"for":"tavern"},
              {"name":"three","left":3,"reset":"2026-12-08T11:54:43Z","at":120},
              {"name":"spent","left":0,"reset":"2099-12-08T11:54:43Z","at":10},
              {"name":"two","left":null,"error":"timed out","at":120}]}"#,
        )
        .unwrap();
        let week = quota.week.unwrap();
        assert_eq!(week.left, 18.0);
        assert_eq!(week.resets_at, rfc3339("2026-12-08T11:36:24Z"));
        assert_eq!(quota.read_at, Some(100));
        assert_eq!(quota.accounts.len(), 5);
        assert_eq!(quota.accounts[1].kept_for.as_deref(), Some("tavern"));
        assert_eq!(quota.accounts[2].read_at, Some(120));
        assert_eq!(quota.accounts[4].error.as_deref(), Some("timed out"));
    }

    #[test]
    fn grok_gives_its_week_and_nothing_else_is_taken_for_it() {
        let answer = |status: &str, period: &str, used: &str, part: &str| {
            format!(
                r#"{{"status":"{status}","plan":"Premium","period":"{period}","usedPercent":{used},
                   "resetsAt":"2026-12-28T18:04:33Z","payAsYouGo":{{"mode":"limited"}},"partialFailure":{part}}}"#
            )
        };
        let quota = grok_usage(&answer("ok", "weekly", "6.5", "null"), 7).unwrap();
        let week = quota.week.unwrap();
        assert_eq!(week.left, 93.5);
        assert_eq!(week.resets_at, rfc3339("2026-12-28T18:04:33Z"));
        assert_eq!(quota.read_at, Some(7));
        for (answer, why) in [
            (answer("error", "weekly", "6.5", "null"), "no usage: error"),
            (answer("ok", "monthly", "6.5", "null"), "period: monthly"),
            (answer("ok", "weekly", "null", "null"), "no weekly usage"),
            (answer("ok", "weekly", "6.5", r#""plan""#), "only part"),
            (
                "Usage limits are managed by your team.".into(),
                "did not read",
            ),
        ] {
            let error = grok_usage(&answer, 7).unwrap_err();
            assert!(error.contains(why), "{error}");
        }
    }
}
