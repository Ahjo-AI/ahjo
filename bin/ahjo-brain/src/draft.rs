//! What was typed and is not in the brain yet, kept in a file beside the
//! app's cache: a crash, a refusal or a brain that is away loses nothing.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// An unsaved page, kept in the app's cache.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Draft {
    pub path: String,
    /// The text the draft was begun from.
    pub base: String,
    /// The version that text was. None: the draft was begun as a new page, or
    /// kept by an app that did not keep versions.
    #[serde(default)]
    pub version: Option<String>,
    pub text: String,
    /// It was typed in a page, which goes to the brain by itself: one found
    /// at a start is what a crash or a brain that was away left.
    #[serde(default)]
    pub goes_by_itself: bool,
}

/// Where a page's draft is kept.
pub fn draft_file(cache: &Path, path: &str) -> PathBuf {
    cache
        .join("drafts")
        .join(format!("{}.json", path.replace(['/', '\\'], "__")))
}

pub fn read_draft(cache: &Path, path: &str) -> Option<Draft> {
    let bytes = std::fs::read(draft_file(cache, path)).ok()?;
    serde_json::from_slice::<Draft>(&bytes)
        .ok()
        .filter(|d| d.path == path)
}

pub fn keep_draft(cache: &Path, draft: &Draft) -> std::io::Result<()> {
    let file = draft_file(cache, &draft.path);
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = file.with_extension(format!("json.{}", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec(draft)?)?;
    std::fs::rename(&tmp, &file)
}

pub fn drop_draft(cache: &Path, path: &str) {
    let _ = std::fs::remove_file(draft_file(cache, path));
}

/// What a note caught and not yet named is kept under: a name of its own,
/// so a note still being filed and the next one caught never share one.
const CAUGHT: &str = "caught/note-";

pub fn caught_key() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    format!("{CAUGHT}{now}")
}

/// The newest note caught and never filed, but those named in `except`.
pub fn caught_draft(cache: &Path, except: &[String]) -> Option<Draft> {
    let prefix = draft_file(cache, CAUGHT);
    let prefix = prefix.file_name()?.to_str()?.trim_end_matches(".json");
    let mut found: Vec<Draft> = std::fs::read_dir(cache.join("drafts"))
        .ok()?
        .flatten()
        .filter(|f| {
            f.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(prefix))
        })
        .filter_map(|f| serde_json::from_slice::<Draft>(&std::fs::read(f.path()).ok()?).ok())
        .filter(|d| d.path.starts_with(CAUGHT) && !except.contains(&d.path))
        .collect();
    found.sort_by(|a, b| a.path.len().cmp(&b.path.len()).then(a.path.cmp(&b.path)));
    found.pop()
}

/// The drafts that go to the brain by themselves.
pub fn unsent(cache: &Path) -> Vec<Draft> {
    let files = std::fs::read_dir(cache.join("drafts"));
    (files.into_iter().flatten().flatten())
        .filter(|file| file.path().extension().is_some_and(|it| it == "json"))
        .filter_map(|file| serde_json::from_slice::<Draft>(&std::fs::read(file.path()).ok()?).ok())
        .filter(|d| d.goes_by_itself)
        .collect()
}

/// A draft of a page that the brain no longer has, but those named in
/// `except`: no page read offers it any more.
pub fn gone_draft(cache: &Path, has: impl Fn(&str) -> bool, except: &[String]) -> Option<Draft> {
    (std::fs::read_dir(cache.join("drafts")).ok()?.flatten())
        .filter(|file| file.path().extension().is_some_and(|it| it == "json"))
        .filter_map(|file| serde_json::from_slice::<Draft>(&std::fs::read(file.path()).ok()?).ok())
        .filter(|d| !d.path.starts_with(CAUGHT) && !has(&d.path) && !except.contains(&d.path))
        .min_by(|a, b| a.path.cmp(&b.path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_is_kept_and_read_back_by_its_page() {
        let dir = std::env::temp_dir().join(format!("brain-drafts-{}", std::process::id()));
        let d = Draft {
            path: "knowledge/a/b.md".into(),
            base: "old".into(),
            version: Some("v1".into()),
            text: "new".into(),
            goes_by_itself: false,
        };
        keep_draft(&dir, &d).unwrap();
        assert_eq!(read_draft(&dir, "knowledge/a/b.md"), Some(d));
        assert_eq!(read_draft(&dir, "knowledge/a/c.md"), None);
        drop_draft(&dir, "knowledge/a/b.md");
        assert_eq!(read_draft(&dir, "knowledge/a/b.md"), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_newest_note_caught_comes_back_but_one_being_filed() {
        let dir = std::env::temp_dir().join(format!("ahjo-brain-caught-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(caught_draft(&dir, &[]), None);
        let note = |path: &str| Draft {
            path: path.into(),
            base: String::new(),
            version: None,
            text: format!("# {path}"),
            goes_by_itself: false,
        };
        for p in ["caught/note-900", "caught/note-1000", "knowledge/a.md"] {
            keep_draft(&dir, &note(p)).unwrap();
        }
        assert_eq!(caught_draft(&dir, &[]), Some(note("caught/note-1000")));
        assert_eq!(
            caught_draft(&dir, &["caught/note-1000".into()]),
            Some(note("caught/note-900"))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
