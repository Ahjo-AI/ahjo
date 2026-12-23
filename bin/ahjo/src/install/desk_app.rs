//! Where the Desk app finds the desks: `desks` in its settings,
//! `desk.json`. An app that names no desk yet gets the address of the
//! server `ahjo install` set up, and every desk of that server with it. One
//! that names any is the user's to change.
//!
//! Settings that cannot be read or written stop no install or uninstall:
//! what was not done is said instead.

use std::path::{Path, PathBuf};

use ahjo_core::Error;
use serde_json::{Value, json};

use super::{Identity, io, write_text};

/// What came of a change to the app's settings.
pub(super) enum Said {
    Nothing,
    Did(String),
    Note(String),
}

/// Has the app show the server at `address` (`host:port`), when it names no
/// desk.
pub(super) fn point_at(address: &str) -> Said {
    let url = format!("http://{address}");
    let changed = change(|desks| {
        if desks.iter().any(|desk| same_url(desk, &url)) {
            return Change::None;
        }
        if !desks.is_empty() {
            return Change::Theirs;
        }
        desks.push(json!({ "url": url }));
        Change::Made
    });
    match changed {
        Ok((_, Change::None)) => Said::Nothing,
        Ok((file, Change::Made)) => Said::Did(format!("wrote {}: {url}", file.display())),
        Ok((_, Change::Theirs)) => Said::Note(format!(
            "The Desk app here opens other desks; to see this one too, add {url} in its settings."
        )),
        Err(error) => Said::Note(format!(
            "The Desk app was not told of {url}: {}. Add it in its settings.",
            error.message
        )),
    }
}

/// Takes the server at `address` out of the app's desks again, where it
/// stands as install wrote it: one the user gave a name or a repository is
/// theirs.
pub(super) fn forget(address: &str) -> Said {
    let url = format!("http://{address}");
    let plain = |desk: &Value| {
        let empty = |key: &str| desk[key].as_str().unwrap_or_default().is_empty();
        same_url(desk, &url) && empty("name") && empty("repo")
    };
    let changed = change(|desks| {
        let before = desks.len();
        desks.retain(|desk| !plain(desk));
        match desks.len() == before {
            true => Change::None,
            false => Change::Made,
        }
    });
    match changed {
        Ok((file, Change::Made)) => Said::Did(format!("took {url} out of {}", file.display())),
        Ok(_) => Said::Nothing,
        Err(error) => Said::Note(format!(
            "The Desk app may still open {url}: {}",
            error.message
        )),
    }
}

enum Change {
    None,
    Made,
    /// The desks there are the user's, and stay.
    Theirs,
}

/// Runs `with` on the app's desks, and writes the settings when it made a
/// change. Answers the file. Settings that do not read as the app's are
/// the user's to mend, and are left.
fn change(with: impl FnOnce(&mut Vec<Value>) -> Change) -> Result<(PathBuf, Change), Error> {
    let file = settings_file()?;
    // Through a link of the user's, not over it.
    let file = std::fs::canonicalize(&file).unwrap_or(file);
    let mut settings = match std::fs::read_to_string(&file) {
        Ok(text) => serde_json::from_str::<Value>(&text).unwrap_or_default(),
        Err(_) if std::fs::symlink_metadata(&file).is_err() => json!({}),
        Err(e) => return Err(io("reading", &file, e)),
    };
    let unread = || Error::new("bad_config", format!("{} does not read", file.display()));
    let desks = (settings.as_object_mut().ok_or_else(unread)?)
        .entry("desks")
        .or_insert_with(|| json!([]));
    let change = with(desks.as_array_mut().ok_or_else(unread)?);
    if matches!(change, Change::Made) {
        write_text(&file, &format!("{settings:#}\n"))?;
    }
    Ok((file, change))
}

fn same_url(desk: &Value, url: &str) -> bool {
    (desk["url"].as_str()).is_some_and(|at| at.trim_end_matches('/') == url)
}

/// The app's settings file, found as the app does (`config_path` in
/// `bin/ahjo-desk/src/desk.rs`).
fn settings_file() -> Result<PathBuf, Error> {
    let named = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(file) = named("AHJO_DESK_CONFIG") {
        return Ok(file.into());
    }
    if let Some(swarm) = named("AHJO_SWARM_CONFIG") {
        return Ok(Path::new(&swarm).with_file_name("desk.json"));
    }
    let dir = Identity::config_dir().map_err(|e| Error::new("no_home", format!("{e:#}")))?;
    Ok(dir.join("desk.json"))
}
