//! Where the Desk app finds the desks: `desks` in its settings,
//! `desk.json`. An app
//! that names no desk yet gets the address of the server `ahjo install`
//! set up, and every desk of that server with it. One that names any is
//! the user's to change.

use std::path::{Path, PathBuf};

use ahjo_core::Error;
use serde_json::{Value, json};

use super::{Identity, io, write_text};

/// Has the app show the server at `address` (`host:port`), when it names no
/// desk. Says what it did, or how to add it by hand.
pub(super) fn point_at(address: &str) -> Result<Said, Error> {
    let url = format!("http://{address}");
    let file = settings_file()?;
    let Some(mut settings) = read(&file)? else {
        return Ok(Said::Note(format!(
            "The Desk app's settings, {}, do not read, so it was not told of {url}.",
            file.display()
        )));
    };
    let desks = settings["desks"].as_array().cloned().unwrap_or_default();
    if desks.iter().any(|desk| names(desk, &url)) {
        return Ok(Said::Nothing);
    }
    if !desks.is_empty() {
        return Ok(Said::Note(format!(
            "The Desk app here opens other desks; to see this one too, add {url} in its settings."
        )));
    }
    settings["desks"] = json!([{ "url": url }]);
    write_text(&file, &format!("{settings:#}\n"))?;
    Ok(Said::Did(format!("wrote {}: {url}", file.display())))
}

/// Takes the server at `address` out of the app's desks again.
pub(super) fn forget(address: &str) -> Result<Option<String>, Error> {
    let url = format!("http://{address}");
    let file = settings_file()?;
    let Some(mut settings) = read(&file)? else {
        return Ok(None);
    };
    let Some(desks) = settings.get_mut("desks").and_then(Value::as_array_mut) else {
        return Ok(None);
    };
    let before = desks.len();
    desks.retain(|desk| !names(desk, &url));
    if desks.len() == before {
        return Ok(None);
    }
    write_text(&file, &format!("{settings:#}\n"))?;
    Ok(Some(format!("took {url} out of {}", file.display())))
}

/// What came of [`point_at`].
pub(super) enum Said {
    Nothing,
    Did(String),
    Note(String),
}

fn names(desk: &Value, url: &str) -> bool {
    desk["url"]
        .as_str()
        .is_some_and(|at| at.trim_end_matches('/') == url)
}

/// The app's settings file, found as the app does (`config_path` in
/// `bin/ahjo-desk/src/desk.rs`).
fn settings_file() -> Result<PathBuf, Error> {
    let named = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    if let Some(file) = named("AHJO_DESK_CONFIG") {
        return Ok(file.into());
    }
    if let Some(swarm) = named("AHJO_SWARM_CONFIG") {
        return Ok(PathBuf::from(swarm).with_file_name("desk.json"));
    }
    let dir = Identity::config_dir().map_err(|e| Error::new("no_home", format!("{e:#}")))?;
    Ok(dir.join("desk.json"))
}

/// What the app's settings say, `{}` when it has none yet; none when they
/// do not read, and are the user's to mend.
fn read(file: &Path) -> Result<Option<Value>, Error> {
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "{}".into(),
        Err(e) => return Err(io("reading", file, e)),
    };
    let settings = serde_json::from_str::<Value>(&text).ok();
    Ok(settings.filter(Value::is_object))
}
