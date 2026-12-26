//! The paths a run folder tells relay copies to leave out (ahjo-x2lg).
//!
//! A folder declares them in [`FILE`] at its top, one path inside the folder
//! a line, such as `archive/` or `data/tmp`; a blank line or one starting
//! with `#` says nothing. A step's copy holds none of them, and landing the
//! step never deletes or writes inside one, so a large archive is not copied
//! for every step. A seat whose brief names one may still read it at its
//! live path. A run reads the declaration once, at its first copy, and
//! keeps to it until it ends; the file itself is copied and landed like any
//! other, so an edit a step lands counts from the next run.

use std::{
    fs, io,
    path::{Component, Path, PathBuf},
};

/// The declaration's name, at the run folder's top.
pub(crate) const FILE: &str = ".ahjo-relay-skip";

/// The name of a run's [`Frozen`], in the run's folder of attempts.
pub(crate) const KEPT: &str = "skip.json";

/// How many entries [`size`] visits before it stops, so a huge archive
/// costs a bounded walk once a run.
pub(crate) const COUNTED: u64 = 200_000;

/// What a run keeps of the declaration: its paths, and their size when
/// the run first read it.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub(crate) struct Frozen {
    pub paths: Vec<PathBuf>,
    pub bytes: u64,
    pub files: u64,
}

/// What the run whose attempts are in `attempts` kept of its folder's
/// declaration, if it has yet.
pub(crate) fn kept(attempts: &Path) -> io::Result<Option<Frozen>> {
    let bytes = match fs::read(attempts.join(KEPT)) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    serde_json::from_slice(&bytes).map(Some).map_err(|error| {
        let run = attempts.file_name().unwrap_or_default().to_string_lossy();
        crate::error::json(&format!("folder-attempts/{run}/skip"), "json", &error)
    })
}

/// The paths `folder` declares, relative to it, in the order written. A
/// line naming anything but a path inside the folder is refused, so a typo
/// never copies what the user meant to leave out.
pub(crate) fn declared(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let text = match fs::read_to_string(folder.join(FILE)) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut paths = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let path = Path::new(line.trim_end_matches('/'));
        let inside = !path.as_os_str().is_empty()
            && !line.contains(['*', '?', '['])
            && path.components().all(|c| matches!(c, Component::Normal(_)));
        if !inside {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "{FILE} line {}: {line:?} is not a path inside the folder (write it as `archive/` or `data/tmp`)",
                    number + 1
                ),
            ));
        }
        if !paths.iter().any(|p: &PathBuf| p == path) {
            paths.push(path.to_owned());
        }
    }
    Ok(paths)
}

/// How much of `folder` the declared `paths` hold now: bytes and files,
/// counted without following a link, inside or above a declared path, and
/// over the first [`COUNTED`] entries; the second is [`COUNTED`] or more
/// when the walk stopped.
pub(crate) fn size(folder: &Path, paths: &[PathBuf]) -> (u64, u64) {
    fn walk(path: &Path, total: &mut (u64, u64), visited: &mut u64) {
        if *visited >= COUNTED {
            return;
        }
        *visited += 1;
        let Ok(metadata) = fs::symlink_metadata(path) else {
            return;
        };
        if metadata.is_dir() {
            for entry in fs::read_dir(path).into_iter().flatten().flatten() {
                walk(&entry.path(), total, visited);
            }
        } else if metadata.is_file() {
            total.0 += metadata.len();
            total.1 += 1;
        }
    }
    let (mut total, mut visited) = ((0, 0), 0);
    for path in paths {
        // A link on the way (`data` in `data/tmp`) leads out of the folder.
        let through_link = path
            .ancestors()
            .skip(1)
            .filter(|parent| !parent.as_os_str().is_empty())
            .any(|parent| fs::symlink_metadata(folder.join(parent)).is_ok_and(|m| m.is_symlink()));
        if !through_link {
            walk(&folder.join(path), &mut total, &mut visited);
        }
    }
    if visited >= COUNTED {
        total.1 = total.1.max(COUNTED);
    }
    total
}

/// `bytes` for a person: `1.1 GB`, `340 KB`, `12 B`.
pub(crate) fn bytes_text(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 1000.0 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if value < 10.0 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, declaration: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ahjo-x2lg-{name}-{}-{:x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(FILE), declaration).unwrap();
        dir
    }

    #[test]
    fn a_declaration_names_paths_inside_the_folder() {
        let dir = folder("parse", "# large\narchive/\n\n  data/tmp \narchive\n");
        assert_eq!(
            declared(&dir).unwrap(),
            [PathBuf::from("archive"), PathBuf::from("data/tmp")]
        );
        for bad in ["../outside", "/abs", "a/../b", "./", "."] {
            fs::write(dir.join(FILE), format!("ok\n{bad}\n")).unwrap();
            let error = declared(&dir).unwrap_err().to_string();
            assert!(error.contains("line 2"), "{bad}: {error}");
        }
        fs::remove_file(dir.join(FILE)).unwrap();
        assert!(declared(&dir).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_damaged_kept_declaration_is_named_and_not_quoted() {
        let dir = folder("kept", "");
        assert!(kept(&dir).unwrap().is_none());
        let damaged = r#"{"paths":[],"bytes":"private","files":0}"#;
        fs::write(dir.join(KEPT), damaged).unwrap();
        let said = kept(&dir).unwrap_err().to_string();
        assert!(!said.contains("private"), "{said}");
        assert!(said.contains("/skip.json, line 1, column "), "{said}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_size_counts_what_the_paths_hold_now() {
        let dir = folder("size", "archive/\nmissing/\n");
        fs::create_dir_all(dir.join("archive/deep")).unwrap();
        fs::write(dir.join("archive/a"), vec![0; 1500]).unwrap();
        fs::write(dir.join("archive/deep/b"), vec![0; 500]).unwrap();
        let paths = declared(&dir).unwrap();
        assert_eq!(size(&dir, &paths), (2000, 2));
        assert_eq!(bytes_text(12), "12 B");
        assert_eq!(bytes_text(2000), "2.0 KB");
        assert_eq!(bytes_text(1_100_000_000), "1.1 GB");
        assert_eq!(bytes_text(340_000), "340 KB");
        fs::remove_dir_all(dir).unwrap();
    }
}
