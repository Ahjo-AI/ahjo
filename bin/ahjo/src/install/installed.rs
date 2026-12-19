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

use super::product::{files, folder, service};
use super::{Unit, follow, health_url, linux_only, state, unit_dir, version_of};

pub const USAGE: &str = "usage: ahjo installed [--unit name] [--unit-dir dir] [--json]";

pub const HELP: &str = "usage: ahjo installed [--unit name] [--unit-dir dir] [--json]
List what ahjo install set up on this machine: Swarm's node and each
instance of Ahjo Desk and Ahjo Brain, one line each, with the address it
answers at, its version and its health: ok, not answering, or stopped. An
instance another machine serves says so, and its health is that machine's.
On a machine that follows a node, the last line says which, whether it
updates by itself, and how its last update went.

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
    let mut summary = table(&rows);
    if let Some((line, _)) = &follows {
        summary.push_str(&format!("\n{line}"));
    }
    Ok(json!({
        "summary": summary,
        "follows": follows.map(|(_, record)| record),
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
                ahjo install desk, an Ahjo Desk."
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
