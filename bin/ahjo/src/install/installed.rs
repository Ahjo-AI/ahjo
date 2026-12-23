//! `ahjo installed`: what `ahjo install` set up on this machine, Swarm's
//! node and each instance of a product, with where it answers, its version
//! and whether it answers now.

use std::path::PathBuf;
use std::time::Duration;

use ahjo_core::Error;
use ahjo_node_kit::NodeClient;
use ahjo_node_kit::product::{Instance, PRODUCTS, Place};
use axum::http::Method;
use serde_json::{Value, json};

use ahjo_core::apps::Report;
use ahjo_node_kit::identity::Identity;
use ahjo_node_kit::serve::followers;
use serde::Serialize;

use super::product::{files, folder, service};
use super::{Unit, connect, follow, halfway, health_url, linux_only, state, unit_dir, version_of};

pub const USAGE: &str = "usage: ahjo installed [--unit name] [--unit-dir dir] [--json]";

pub const HELP: &str = "usage: ahjo installed [--unit name] [--unit-dir dir] [--json]
List what ahjo install set up on this machine: Swarm's node and each
instance of Ahjo Desk and Ahjo Brain, one line each, with the address it
answers at, its version and its health: ok, not answering, or stopped. An
instance another machine serves says so, and its health is that machine's.
Under them, each connection a server here has to another product: working,
off, or why it does not work.
An upgrade that was stopped halfway is said, with what puts it right.
On a machine that follows a node, a line says which, whether it
updates by itself, and how its last update went. On the node, a table
follows of each machine that installs from it, as that machine last
reported: its products and versions, current or behind this node's build,
its last update and any error, and offline, with when it was last heard
from, after a day without a report.

  --unit      name: the node's unit is <name>.service (default ahjo)
  --unit-dir  dir: where units live (default ~/.config/systemd/user)
  --json      the answer as JSON";

/// One thing installed.
struct Row {
    product: &'static str,
    instance: Option<String>,
    address: String,
    version: Option<String>,
    health: &'static str,
    detail: String,
    unit: Option<String>,
    config: Option<PathBuf>,
    data: Option<PathBuf>,
    home: bool,
}

pub async fn list(args: &[String]) -> Result<Value, Error> {
    let bad = |why: String| Error::new("bad_arguments", format!("{why}\n{USAGE}"));
    let (mut unit, mut dir) = ("ahjo".to_owned(), None);
    let mut args = args.iter();
    while let Some(word) = args.next() {
        match word.as_str() {
            "--json" => {}
            "--unit" | "--unit-dir" => {
                let value = (args.next()).ok_or_else(|| bad(format!("{word} needs a value")))?;
                match word.as_str() {
                    "--unit" => unit = value.clone(),
                    _ => dir = Some(PathBuf::from(value)),
                }
            }
            _ => return Err(bad(format!("unexpected {word}"))),
        }
    }
    linux_only()?;
    let units = unit_dir(dir.as_deref())?;
    let mut rows = Vec::new();
    let node_service = format!("{unit}.service");
    let node_file = units.join(&node_service);
    if let Ok(text) = std::fs::read_to_string(&node_file) {
        rows.push(match Unit::parse(&text, &node_file) {
            Ok(node) => {
                let (health, detail, version) =
                    checked(&node.listen, None, Some(&node_service)).await;
                Row {
                    product: "swarm",
                    instance: None,
                    version: version.or_else(|| version_of(&node.binary).ok()),
                    address: node.listen,
                    health,
                    detail,
                    unit: Some(node_service),
                    config: node.config,
                    data: None,
                    home: false,
                }
            }
            Err(error) => unreadable("swarm", None, error, Some(node_file)),
        });
    }
    for product in PRODUCTS {
        for file in files(&folder(*product)?)? {
            let name = file
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let instance = match Instance::load(*product, &file) {
                Ok(instance) => instance,
                Err(error) => {
                    rows.push(unreadable(product.name, Some(name), error, Some(file)));
                    continue;
                }
            };
            let service = service(*product, &name);
            let (address, unit, data, home) = match &instance.place {
                Place::Home(home) => (home.to_string(), None, None, true),
                Place::Here(here) => (
                    here.listen.to_string(),
                    Some(service.clone()),
                    Some(here.data.clone()),
                    false,
                ),
            };
            let (health, detail, version) =
                checked(&address, Some((product.name, &name)), unit.as_deref()).await;
            let detail = match home {
                true => format!("served by another machine; {detail}"),
                false => detail,
            };
            rows.push(Row {
                product: product.name,
                instance: Some(name),
                address,
                version,
                health,
                detail,
                unit,
                config: Some(file),
                data,
                home,
            });
        }
    }
    let follows = follow::told();
    let connections = connect::listed().await?;
    let mut summary = table(&rows);
    if !connections.is_empty() {
        summary.push('\n');
    }
    for (line, _) in &connections {
        summary.push_str(&format!("\n{line}"));
    }
    if let Some((line, _)) = &follows {
        summary.push_str(&format!("\n{line}"));
    }
    let halfway = halfway::told();
    if let Some(line) = &halfway {
        summary.push_str(&format!("\n{line}"));
    }
    // What this node runs is what it hands out to the machines that follow it.
    let runs = (rows.iter())
        .find(|row| row.product == "swarm")
        .and_then(|row| row.version.clone());
    let reports = Identity::config_dir()
        .map(|dir| followers::kept(&followers::folder(&dir)))
        .unwrap_or_default();
    let machines = machines(reports, runs.as_deref(), now());
    if !machines.is_empty() {
        summary.push_str(&format!(
            "\n\n{}",
            machines_table(&machines, runs.as_deref())
        ));
    }
    Ok(json!({
        "summary": summary,
        "stopped_upgrade": halfway,
        "follows": follows.map(|(_, record)| record),
        "machines": machines,
        "connections": connections.iter().map(|(_, record)| record).collect::<Vec<_>>(),
        "installed": rows.iter().map(|row| json!({
            "product": row.product,
            "instance": row.instance,
            "address": row.address,
            "version": row.version,
            "health": row.health,
            "detail": row.detail,
            "unit": row.unit,
            "config": row.config,
            "data": row.data,
            "home": row.home,
        })).collect::<Vec<_>>(),
    }))
}

fn unreadable(
    product: &'static str,
    instance: Option<String>,
    error: Error,
    config: Option<PathBuf>,
) -> Row {
    Row {
        product,
        instance,
        address: "-".into(),
        version: None,
        health: "unreadable",
        detail: error.message,
        unit: None,
        config,
        data: None,
        home: false,
    }
}

/// Whether what listens at `address` answers, as `server` when one is
/// named: its health, what to say about it, and the version it answers as.
/// Silence from one whose unit (`service`) is not running is `stopped`.
async fn checked(
    address: &str,
    server: Option<(&str, &str)>,
    service: Option<&str>,
) -> (&'static str, String, Option<String>) {
    let asked = async {
        let client = NodeClient::new(Some(&health_url(address)))?;
        client.request(Method::GET, "/api/health", None, None).await
    };
    let answer = tokio::time::timeout(Duration::from_secs(2), asked).await;
    let silent = |why: String| match service.map(|service| (service, state(service))) {
        Some((service, unit)) if unit != "active" && unit != "activating" => {
            ("stopped", format!("{service} is {unit}"), None)
        }
        _ => ("not answering", why, None),
    };
    let health = match answer {
        Ok(Ok((health, _))) => health,
        Ok(Err(error)) => return silent(format!("{error:#}")),
        Err(_) => return silent("/api/health did not answer within 2 s".into()),
    };
    let version = health["version"].as_str().map(str::to_owned);
    let named = (health["product"].as_str()).zip(health["instance"].as_str());
    if let Some(server) = server
        && named != Some(server)
    {
        let other = named.map_or("a server that does not say which".into(), |(p, i)| {
            format!("{p}/{i}")
        });
        return (
            "not answering",
            format!("{other} answers there instead"),
            None,
        );
    }
    match health["status"].as_str() {
        Some("ok") => ("ok", String::new(), version),
        other => (
            "not answering",
            format!("it says status {}", other.unwrap_or("none")),
            version,
        ),
    }
}

/// The text answer: one aligned line each.
fn table(rows: &[Row]) -> String {
    if rows.is_empty() {
        return "Nothing is installed here. ahjo install puts Swarm in place; \
                ahjo install desk, an Ahjo Desk; ahjo install brain, an Ahjo Brain."
            .into();
    }
    let mut lines = vec![[
        "PRODUCT".to_owned(),
        "INSTANCE".into(),
        "ADDRESS".into(),
        "VERSION".into(),
        "HEALTH".into(),
    ]];
    for row in rows {
        let mut health = row.health.to_owned();
        if !row.detail.is_empty() {
            health.push_str(&format!(" ({})", row.detail));
        }
        lines.push([
            row.product.to_owned(),
            row.instance.clone().unwrap_or_else(|| "-".into()),
            row.address.clone(),
            row.version.clone().unwrap_or_else(|| "-".into()),
            health,
        ]);
    }
    let widths: Vec<usize> = (0..4)
        .map(|column| {
            lines
                .iter()
                .map(|line| line[column].len())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let lines: Vec<String> = (lines.iter())
        .map(|line| {
            let mut text = String::new();
            for (column, width) in widths.iter().enumerate() {
                text.push_str(&format!("{:width$}  ", line[column]));
            }
            text.push_str(&line[4]);
            text
        })
        .collect();
    lines.join("\n")
}

/// How long a machine may go without reporting before it counts as
/// offline: it reports at least twice a day while it runs.
const OFFLINE_AFTER: u64 = 24 * 60 * 60;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs())
}

/// One machine that installs from this node, as it last reported.
#[derive(Debug, Serialize)]
struct Machine {
    /// `user@device-environment`, the report's file name.
    machine: String,
    /// `current`, `behind`, `offline` or `unreadable`.
    state: &'static str,
    /// Whether a product it reported is at another build than this node's.
    behind: bool,
    /// When it last reported, by this node's clock; the report says it
    /// too.
    #[serde(skip)]
    seen_at: Option<u64>,
    #[serde(flatten)]
    report: Option<Report>,
    /// Why its report does not read.
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// Each machine's state from its report: behind when a product of it is
/// not at `runs`, this node's build; offline when its report is older
/// than [`OFFLINE_AFTER`] at `now`.
fn machines(
    reports: Vec<(PathBuf, Result<Report, String>)>,
    runs: Option<&str>,
    now: u64,
) -> Vec<Machine> {
    (reports.into_iter())
        .map(|(path, read)| {
            let machine = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            match read {
                Err(why) => Machine {
                    machine,
                    state: "unreadable",
                    behind: false,
                    seen_at: None,
                    report: None,
                    error: Some(format!("{}: {why}", path.display())),
                },
                Ok(report) => {
                    let behind = runs.is_some_and(|runs| {
                        (report.products.iter())
                            .any(|p| p.version.as_deref().is_some_and(|v| v != runs))
                    });
                    let seen_at = report.seen_at;
                    let offline = seen_at.is_none_or(|at| now.saturating_sub(at) > OFFLINE_AFTER);
                    Machine {
                        machine,
                        state: match (offline, behind) {
                            (true, _) => "offline",
                            (false, true) => "behind",
                            (false, false) => "current",
                        },
                        behind,
                        seen_at,
                        report: Some(report),
                        error: None,
                    }
                }
            }
        })
        .collect()
}

/// How long ago `at` was at `now`, in words.
fn ago(at: u64, now: u64) -> String {
    let ago = now.saturating_sub(at);
    match ago {
        0..120 => "just now".to_owned(),
        120..7200 => format!("{} minutes ago", ago / 60),
        7200..172800 => format!("{} hours ago", ago / 3600),
        _ => format!("{} days ago", ago / 86400),
    }
}

/// The machines as text: one aligned line each.
fn machines_table(machines: &[Machine], runs: Option<&str>) -> String {
    let now = now();
    let mut lines = vec![[
        "MACHINE".to_owned(),
        "PRODUCTS".into(),
        "STATE".into(),
        "LAST UPDATE".into(),
    ]];
    for machine in machines {
        let Some(report) = &machine.report else {
            lines.push([
                machine.machine.clone(),
                "-".into(),
                machine.state.into(),
                machine.error.clone().unwrap_or_default(),
            ]);
            continue;
        };
        // Products at one version are named together, then the version.
        let mut groups: Vec<(Option<&str>, Vec<String>)> = Vec::new();
        for product in &report.products {
            let name = match &product.instance {
                Some(instance) => format!("{}/{instance}", product.product),
                None => product.product.clone(),
            };
            let version = product.version.as_deref();
            match groups.iter_mut().find(|(v, _)| *v == version) {
                Some((_, names)) => names.push(name),
                None => groups.push((version, vec![name])),
            }
        }
        let products = groups
            .iter()
            .map(|(version, names)| format!("{} {}", names.join(", "), version.unwrap_or("?")))
            .collect::<Vec<_>>()
            .join("; ");
        let mut state = machine.state.to_owned();
        if let Some(at) = machine.seen_at.filter(|_| machine.state == "offline") {
            state = format!("offline, last seen {}", ago(at, now));
            if machine.behind {
                state.push_str(", behind");
            }
        }
        let last = match &report.last {
            None => "-".to_owned(),
            Some(last) => match &last.error {
                Some(error) => format!(
                    "failed {}: {} ({})",
                    ago(last.at, now),
                    error.message,
                    error.code
                ),
                None => format!("{} {}", last.outcome, ago(last.at, now)),
            },
        };
        let last = match report.automatic {
            Some(false) => format!("{last}; updates only by hand"),
            _ => last,
        };
        lines.push([
            format!("{} ({})", machine_name(report), report.environment),
            products,
            state,
            last,
        ]);
    }
    let widths: Vec<usize> = (0..3)
        .map(|column| {
            lines
                .iter()
                .map(|line| line[column].len())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let head = format!(
        "Machines that install from this node, which runs {}:",
        runs.unwrap_or("no build here now")
    );
    let lines: Vec<String> = (lines.iter())
        .map(|line| {
            let mut text = String::new();
            for (column, width) in widths.iter().enumerate() {
                text.push_str(&format!("{:width$}  ", line[column]));
            }
            text.push_str(&line[3]);
            text
        })
        .collect();
    format!("{head}\n{}", lines.join("\n"))
}

/// `user@device`.
fn machine_name(report: &Report) -> String {
    format!("{}@{}", report.user, report.device)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_core::apps::ReportedProduct;

    fn report(version: &str, seen_at: u64) -> Report {
        Report {
            device: "laptop".into(),
            user: "perttu".into(),
            environment: "windows".into(),
            products: vec![ReportedProduct {
                product: "ahjo-swarm.exe".into(),
                instance: None,
                version: Some(version.into()),
                health: None,
            }],
            automatic: None,
            last: None,
            seen_at: Some(seen_at),
        }
    }

    fn states(reports: Vec<Report>, now: u64) -> Vec<(&'static str, bool)> {
        let reports = (reports.into_iter().enumerate())
            .map(|(n, r)| (PathBuf::from(format!("{n}.json")), Ok(r)))
            .collect();
        machines(reports, Some("0.0.1+new"), now)
            .iter()
            .map(|m| (m.state, m.behind))
            .collect()
    }

    #[test]
    fn a_machine_is_current_behind_or_offline_after_a_day_unheard() {
        let now = 10 * OFFLINE_AFTER;
        assert_eq!(
            states(
                vec![
                    report("0.0.1+new", now - 60),
                    report("0.0.1+old", now - 60),
                    report("0.0.1+new", now - OFFLINE_AFTER - 1),
                    report("0.0.1+old", now - 3 * OFFLINE_AFTER),
                ],
                now
            ),
            [
                ("current", false),
                ("behind", true),
                ("offline", false),
                ("offline", true)
            ]
        );
    }

    #[test]
    fn the_table_says_when_an_offline_machine_was_last_seen() {
        let at = now() - 3 * 86400;
        let reports = vec![(PathBuf::from("a.json"), Ok(report("0.0.1+old", at)))];
        let text = machines_table(
            &machines(reports, Some("0.0.1+new"), now()),
            Some("0.0.1+new"),
        );
        assert!(
            text.contains("perttu@laptop (windows)")
                && text.contains("offline, last seen 3 days ago, behind")
                && text.contains("ahjo-swarm.exe 0.0.1+old"),
            "{text}"
        );
    }
}
