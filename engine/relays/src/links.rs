//! Reading definition files that may be symlinks, for example a relay kept
//! in a repository. A link is followed; one whose target cannot be opened is
//! named as a broken link instead of a missing file.

use std::io::ErrorKind;
use std::path::Path;

use crate::Error;

/// Reads a definition file through any symlink. Only a regular file is read,
/// since a FIFO or a device would block or never end.
pub fn read_definition(path: &Path) -> Result<String, Error> {
    let lock = crate::write::file_lock(path);
    let _guard = lock.lock().unwrap_or_else(|error| error.into_inner());
    let text = read_raw(path)?;
    let kind = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| {
            if name.ends_with(".relay.toml") {
                Some(crate::document_migrate::DocumentKind::Relay)
            } else if name.ends_with(".layout.toml") {
                Some(crate::document_migrate::DocumentKind::Layout)
            } else if name.ends_with(".comments.toml") {
                Some(crate::document_migrate::DocumentKind::Comments)
            } else {
                None
            }
        });
    match kind
        .map(|kind| {
            let created = matches!(kind, crate::document_migrate::DocumentKind::Comments)
                .then(|| relay_created(path))
                .flatten();
            crate::document_migrate::upgrade_document(
                &text,
                kind,
                |_, _, id| {
                    let relays = path.parent()?;
                    let root = relays.parent()?;
                    (relays.file_name()?.to_str()? == "relays")
                        .then(|| crate::Store::new(root).saved_agents().read(id).ok())
                        .flatten()
                },
                created.as_deref(),
            )
        })
        .transpose()?
    {
        Some(Some(upgraded)) => {
            // Read before the start upgraded it: the build is not known
            // here, so the next start of any build drops the copy.
            crate::write::publish_upgrade(path, text.as_bytes(), upgraded.as_bytes(), "")
                .map_err(crate::error::io)?;
            Ok(upgraded)
        }
        _ => Ok(text),
    }
}

/// When the relay a `comments/<slug>.comments.toml` belongs to was first
/// saved: its first kept revision, or the relay itself while it is at its
/// first. Read as plain TOML, in whichever schema it was kept.
pub(crate) fn relay_created(comments: &Path) -> Option<String> {
    let slug = comments
        .file_name()?
        .to_str()?
        .strip_suffix(".comments.toml")?;
    let root = comments.parent()?.parent()?;
    let saved_at = |path: &Path, first_only: bool| -> Option<String> {
        let relay: toml::Table = std::fs::read_to_string(path).ok()?.parse().ok()?;
        if first_only && relay.get("rev")?.as_integer()? != 1 {
            return None;
        }
        let at = relay.get("updated_at").or_else(|| relay.get("updatedAt"))?;
        at.as_str()
            .map(str::to_owned)
            .or_else(|| at.as_datetime().map(ToString::to_string))
    };
    let first = crate::relay_history::files(root, slug)
        .ok()?
        .into_iter()
        .next();
    match first {
        Some(first) => saved_at(&first, false),
        None => saved_at(
            &root.join("relays").join(format!("{slug}.relay.toml")),
            true,
        ),
    }
}

pub(crate) fn read_raw(path: &Path) -> Result<String, Error> {
    let shown = path.display();
    let link = match std::fs::symlink_metadata(path) {
        Err(err) if err.kind() == ErrorKind::NotFound => {
            return Err(Error::new("not_found", shown.to_string()));
        }
        Err(err) => return Err(Error::new("io", format!("{shown}: {err}"))),
        Ok(metadata) => metadata,
    };
    let metadata = match std::fs::metadata(path) {
        Ok(metadata) => metadata,
        Err(err) if link.file_type().is_symlink() => return Err(broken_link(path, &err)),
        Err(err) => return Err(Error::new("io", format!("{shown}: {err}"))),
    };
    if !metadata.is_file() {
        return Err(Error::new("io", format!("{shown} is not a regular file")));
    }
    let bytes = std::fs::read(path).map_err(|err| Error::new("io", format!("{shown}: {err}")))?;
    String::from_utf8(bytes)
        .map_err(|_| Error::new("invalid_definition_source", format!("{shown} is not UTF-8")))
}

fn broken_link(path: &Path, err: &std::io::Error) -> Error {
    let target =
        std::fs::read_link(path).map_or_else(|_| "?".to_owned(), |t| t.display().to_string());
    let problem = match err.kind() {
        ErrorKind::NotFound => "does not exist".to_owned(),
        ErrorKind::PermissionDenied => "Ahjo's user may not reach".to_owned(),
        _ => format!("cannot be reached: {err}"),
    };
    Error::new(
        "broken_link",
        format!(
            "{} is a symlink to {target}, which {problem}",
            path.display()
        ),
    )
}

/// The names in a directory that end with `suffix`, without it, sorted. A
/// missing directory holds none.
pub fn list_names(dir: &Path, suffix: &str) -> Result<Vec<String>, Error> {
    names_in(dir, suffix).map_err(|err| Error::new("io", format!("{}: {err}", dir.display())))
}

/// [`list_names`], with an error that does not say which directory it was.
pub(crate) fn names_in(dir: &Path, suffix: &str) -> std::io::Result<Vec<String>> {
    let entries = match std::fs::read_dir(dir) {
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut names = Vec::new();
    for entry in entries {
        if let Some(name) = entry?
            .file_name()
            .to_str()
            .and_then(|n| n.strip_suffix(suffix))
        {
            names.push(name.to_owned());
        }
    }
    names.sort();
    Ok(names)
}
