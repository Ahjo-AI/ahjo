//! Where the Desk and Brain apps find what they show: `desks` in the Desk
//! app's settings, `desk.json`, and `from` in the Brain app's, `brain.json`.
//!
//! A Desk app that names no desk yet gets the address of the server `ahjo
//! install` set up, and every desk of that server with it. A Brain app looks
//! at this machine's own port by itself, so it is told only of a server
//! elsewhere, and only of the first. What an app already names is the user's to change.
//!
//! Settings that cannot be read or written stop no install or uninstall:
//! what was not done is said instead.

use std::path::{Path, PathBuf};

use ahjo_core::Error;
use ahjo_node_kit::product::{BRAIN, Product};
use serde_json::{Map, Value, json};

use super::product::{files, folder};
use super::{Identity, io, write_text};

/// What came of a change to an app's settings.
pub(super) enum Said {
    Nothing,
    Did(String),
    Note(String),
}

/// Has the product's app show the server at `address` (`host:port`), when
/// it names none.
pub(super) fn point_at(product: Product, address: &str) -> Said {
    let title = product.title;
    let url = format!("http://{address}");
    let changed = match product.name {
        "brain" => change(product, |settings| {
            // With another brain here, the app opens that one by itself.
            let others = folder(product).and_then(|folder| files(&folder));
            let is_only = others.is_ok_and(|files| files.len() < 2);
            point_brain(settings, &url, is_only)
        }),
        _ => change(product, |settings| {
            let desks = settings.entry("desks").or_insert_with(|| json!([]));
            Some(point_desks(desks.as_array_mut()?, &url))
        }),
    };
    match changed {
        Ok((_, Change::None)) => Said::Nothing,
        Ok((file, Change::Made)) => Said::Did(format!("wrote {}: {url}", file.display())),
        Ok((file, Change::Theirs)) => Said::Note(match product.name {
            "brain" => format!(
                "The {title} app here opens another brain; to open this one, set \"from\" to \
                 {url} in {}.",
                file.display()
            ),
            _ => format!(
                "The Desk app here opens other desks; to see this one too, add {url} in its \
                 settings."
            ),
        }),
        Err(error) => Said::Note(format!(
            "The {title} app was not told of {url}: {}. {}",
            error.message,
            match product.name {
                "brain" => format!("Open it with {} --from {url}.", product.app),
                _ => "Add it in its settings.".into(),
            }
        )),
    }
}

/// Takes the server at `address` out of the app's settings again, where it
/// stands as install wrote it: a desk the user gave a name or a repository
/// is theirs.
pub(super) fn forget(product: Product, address: &str) -> Said {
    let url = format!("http://{address}");
    let changed = match product.name {
        "brain" => change(product, |settings| {
            if !settings.get("from").is_some_and(|from| is_at(from, &url)) {
                return Some(Change::None);
            }
            settings.remove("from");
            Some(Change::Made)
        }),
        _ => change(product, |settings| {
            let desks = settings.entry("desks").or_insert_with(|| json!([]));
            Some(forget_desk(desks.as_array_mut()?, &url))
        }),
    };
    match changed {
        Ok((file, Change::Made)) => Said::Did(format!("took {url} out of {}", file.display())),
        Ok(_) => Said::Nothing,
        Err(error) => Said::Note(format!(
            "The {} app may still open {url}: {}",
            product.title, error.message
        )),
    }
}

fn point_desks(desks: &mut Vec<Value>, url: &str) -> Change {
    if desks.iter().any(|desk| is_at(&desk["url"], url)) {
        return Change::None;
    }
    if !desks.is_empty() {
        return Change::Theirs;
    }
    desks.push(json!({ "url": url }));
    Change::Made
}

fn forget_desk(desks: &mut Vec<Value>, url: &str) -> Change {
    let plain = |desk: &Value| {
        let empty = |key: &str| desk[key].as_str().unwrap_or_default().is_empty();
        is_at(&desk["url"], url) && empty("name") && empty("repo")
    };
    let before = desks.len();
    desks.retain(|desk| !plain(desk));
    match desks.len() == before {
        true => Change::None,
        false => Change::Made,
    }
}

fn point_brain(settings: &mut Map<String, Value>, url: &str, is_only: bool) -> Option<Change> {
    let own = format!("http://127.0.0.1:{}", BRAIN.port);
    let from = match settings.get("from") {
        None | Some(Value::Null) => None,
        Some(from) => Some(from.as_str()?),
    };
    Some(match from {
        None if url == own => Change::None,
        None if !is_only => Change::Theirs,
        None => {
            settings.insert("from".into(), url.into());
            Change::Made
        }
        Some(from) if from.trim_end_matches('/') == url => Change::None,
        Some(_) => Change::Theirs,
    })
}

enum Change {
    None,
    Made,
    /// What the settings name is the user's, and stays.
    Theirs,
}

/// Runs `with` on the app's settings, and writes them when it made a
/// change. Answers the file. Settings that do not read as the app's, for
/// which `with` answers none, are the user's to mend, and are left.
fn change(
    product: Product,
    with: impl FnOnce(&mut Map<String, Value>) -> Option<Change>,
) -> Result<(PathBuf, Change), Error> {
    let file = settings_file(product)?;
    // Through a link of the user's, not over it.
    let file = std::fs::canonicalize(&file).unwrap_or(file);
    let mut settings = match std::fs::read_to_string(&file) {
        Ok(text) => serde_json::from_str::<Value>(&text).unwrap_or_default(),
        Err(_) if std::fs::symlink_metadata(&file).is_err() => json!({}),
        Err(e) => return Err(io("reading", &file, e)),
    };
    let change = (settings.as_object_mut())
        .and_then(with)
        .ok_or_else(|| Error::new("bad_config", format!("{} does not read", file.display())))?;
    if matches!(change, Change::Made) {
        write_text(&file, &format!("{settings:#}\n"))?;
    }
    Ok((file, change))
}

fn is_at(named: &Value, url: &str) -> bool {
    (named.as_str()).is_some_and(|at| at.trim_end_matches('/') == url)
}

/// The app's settings file, found as the app does (`config_path` in
/// `bin/ahjo-desk/src/desk.rs`, `settings_path` in
/// `bin/ahjo-brain/src/source.rs`).
fn settings_file(product: Product) -> Result<PathBuf, Error> {
    let named = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    let file = format!("{}.json", product.name);
    if let Some(own) = named(&format!("AHJO_{}_CONFIG", product.name.to_uppercase())) {
        return Ok(own.into());
    }
    if let Some(swarm) = named("AHJO_SWARM_CONFIG") {
        return Ok(Path::new(&swarm).with_file_name(file));
    }
    let dir = Identity::config_dir().map_err(|e| Error::new("no_home", format!("{e:#}")))?;
    Ok(dir.join(file))
}
