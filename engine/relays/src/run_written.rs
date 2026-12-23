//! What a folder run's steps wrote. Each works in a copy of the run folder
//! ([`crate::run_folder`]), so what an attempt changed is the difference
//! between its copy and the copy it started from, never what the folder's
//! own file times say: others write there too.
use crate::folder_snapshot::Changes;
use crate::{Coordinator, RunEvent};
use ahjo_relay_model::WrittenFile;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::{fs, io};

/// The ledger's record of what an attempt changed, made as it is sealed:
/// the copies go when the run ends.
pub(crate) const CHANGES: &str = "folder_attempt_changes";

/// The most paths a record lists of each kind, and their bytes together, so
/// that it stays well inside what a ledger event may hold.
const MOST: usize = 200;
const MOST_BYTES: usize = 128 * 1024;

/// An attempt's changes, each path relative to the run folder.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(crate) struct Record {
    /// Files made or changed, hidden ones left out; those of a dependency
    /// or build folder counted as one entry.
    written: Vec<WrittenFile>,
    /// Files and folders removed, a folder standing for what it held. Text,
    /// as `written` is: a name that is not UTF-8 must not stop the seal.
    removed: Vec<String>,
    /// More changed than is listed.
    #[serde(default)]
    truncated: bool,
}

impl Record {
    /// What `changes` says of the copy at `work`, without the paths landing
    /// never touches (`skipped`).
    pub(crate) fn of(work: &Path, changes: &Changes, skipped: &[PathBuf]) -> Self {
        let listed = |path: &&PathBuf| {
            !skipped.iter().any(|skip| path.starts_with(skip))
                && !path.components().any(
                    |part| matches!(part, Component::Normal(n) if n.to_string_lossy().starts_with('.')),
                )
        };
        let mut folders: BTreeMap<PathBuf, Option<&str>> = BTreeMap::new();
        let mut files: BTreeMap<PathBuf, WrittenFile> = BTreeMap::new();
        for path in changes.written.iter().filter(listed) {
            let size = fs::symlink_metadata(work.join(path)).map_or(0, |meta| meta.len());
            // The outermost folder that folds stands for all under it.
            let mut above: Vec<_> = path.ancestors().skip(1).collect();
            above.pop();
            let fold = above.into_iter().rev().find_map(|folder| {
                let what = *folders
                    .entry(folder.to_owned())
                    .or_insert_with(|| crate::run_evidence::folded(&work.join(folder)));
                what.map(|what| (folder, what))
            });
            let (path, folded) = fold.map_or((path.as_path(), ""), |(folder, what)| (folder, what));
            let entry = files.entry(path.to_owned()).or_insert_with(|| WrittenFile {
                path: path.to_string_lossy().into_owned(),
                size: 0,
                files: 0,
                more: false,
                folded: folded.to_owned(),
                copy: String::new(),
            });
            entry.size += size;
            entry.files += u64::from(!folded.is_empty());
        }
        let mut record = Record::default();
        let mut bytes = 0;
        let mut fits = |listed: usize, path: &Path| {
            bytes += path.as_os_str().len();
            listed < MOST && bytes <= MOST_BYTES
        };
        for (path, file) in files {
            if fits(record.written.len(), &path) {
                record.written.push(file);
            } else {
                record.truncated = true;
            }
        }
        for path in changes.removed.iter().filter(listed) {
            if fits(record.removed.len(), path) {
                record.removed.push(path.to_string_lossy().into_owned());
            } else {
                record.truncated = true;
            }
        }
        record
    }
}

/// The run folder's files as its steps' attempts left them.
#[derive(Default)]
struct Folder {
    files: BTreeMap<PathBuf, WrittenFile>,
    truncated: bool,
}

impl Folder {
    /// An attempt's changes reached the run folder at `cwd`.
    fn land(&mut self, cwd: &Path, record: &Record) {
        self.files
            .retain(|path, _| !record.removed.iter().any(|gone| path.starts_with(gone)));
        // A file that became a folder is gone too.
        for file in &record.written {
            for above in Path::new(&file.path).ancestors().skip(1) {
                self.files.remove(above);
            }
        }
        self.add(cwd, record, None);
    }

    /// Lists an attempt's files: in the run folder, or in its own `copy`
    /// while they have not landed.
    fn add(&mut self, cwd: &Path, record: &Record, copy: Option<&Path>) {
        self.truncated |= record.truncated;
        for file in &record.written {
            let mut file = file.clone();
            let path = PathBuf::from(&file.path);
            if let Some(copy) = copy {
                file.copy = copy.join(&path).to_string_lossy().into_owned();
            }
            file.path = cwd.join(&path).to_string_lossy().into_owned();
            self.files.insert(path, file);
        }
    }
}

fn number(event: &RunEvent, key: &str) -> Option<u64> {
    event.data.get(key).and_then(serde_json::Value::as_u64)
}

/// What the steps of folder run `id` wrote into its folder at `cwd`, and,
/// until the run is `ended`, what each step's last attempt changed that has
/// not landed. A step still working is listed once it finishes or its run
/// blocks. The second value says that more was written than is listed.
pub(crate) fn written(
    c: &Coordinator,
    id: &str,
    events: &[RunEvent],
    cwd: &Path,
    ended: bool,
) -> io::Result<(Vec<WrittenFile>, bool)> {
    let mut records: BTreeMap<(&str, i64), Record> = BTreeMap::new();
    for event in events.iter().filter(|e| e.kind == CHANGES) {
        let record = serde_json::from_value(serde_json::Value::Object(event.data.clone()))
            .map_err(io::Error::other)?;
        records.insert((&event.card_id, event.attempt), record);
    }
    let mut folder = Folder::default();
    for event in events {
        let landed = match event.kind.as_str() {
            "folder_attempt_published" => Some((event.card_id.as_str(), event.attempt)),
            // Only the verdict that landed an attempt names its step.
            "gate_verdict" if event.data.contains_key("folder_step_id") => {
                number(event, "folder_attempt_seq")
                    .and_then(|seq| events.iter().find(|e| e.seq == seq))
                    .map(|copy| (copy.card_id.as_str(), copy.attempt))
            }
            _ => None,
        };
        if let Some(record) = landed.and_then(|attempt| records.get(&attempt)) {
            folder.land(cwd, record);
        }
    }
    if !ended {
        let (waiting, incomplete) = waiting(c, id, events, &records)?;
        folder.truncated |= incomplete;
        for (copy, record) in waiting {
            folder.add(cwd, &record, Some(&copy));
        }
    }
    Ok((folder.files.into_values().collect(), folder.truncated))
}

/// Each step's attempt whose changes have not landed, with its copy, and
/// whether one is left out because its copy cannot be read: its seat may
/// still work in it, or left there what no copy can hold, such as a socket.
/// The rest of the evidence, the block's reason above all, stands without.
fn waiting<'a>(
    c: &Coordinator,
    id: &str,
    events: &'a [RunEvent],
    records: &BTreeMap<(&'a str, i64), Record>,
) -> io::Result<(Vec<(PathBuf, Record)>, bool)> {
    let blocked = events
        .iter()
        .rev()
        .find(|e| {
            matches!(
                e.kind.as_str(),
                "run_started" | "run_resumed" | "run_blocked"
            )
        })
        .is_some_and(|e| e.kind == "run_blocked");
    // Each step's last start.
    let mut steps: BTreeMap<&str, &RunEvent> = BTreeMap::new();
    for event in events.iter().filter(|e| {
        e.kind == "card_started"
            && e.data.get("card_kind").and_then(|v| v.as_str()) == Some("step")
            && e.data.get("reason").and_then(|v| v.as_str()) != Some("judge")
    }) {
        steps.insert(&event.card_id, event);
    }
    let pending = crate::run_folder::pending(events);
    let mut found = Vec::new();
    let mut incomplete = false;
    for (node, last) in steps {
        // A chosen attempt that cannot land is the one that waits.
        let chosen = pending
            .filter(|p| p.data.get("folder_step_id").and_then(|v| v.as_str()) == Some(node))
            .and_then(|p| number(p, "folder_attempt_seq"))
            .and_then(|seq| events.iter().find(|e| e.seq == seq))
            .map(|copy| copy.attempt);
        if chosen.is_none() && !records.contains_key(&(node, last.attempt)) {
            if blocked {
                // The last attempt, stopped before it finished: compared
                // now. What it undid of an earlier one is not listed.
                match crate::run_folder::unfinished(c, id, node, last.attempt) {
                    Ok(Some(changed)) => {
                        found.push(changed);
                        continue;
                    }
                    Ok(None) => {}
                    Err(_) => {
                        incomplete = true;
                        continue;
                    }
                }
            } else if crate::run_folder::sealed(c, id, node, last.attempt) {
                // It finished with nothing changed, so it has no record.
                continue;
            }
        }
        let selected = crate::run_folder::last_selection(events, node);
        let attempt = chosen.or_else(|| {
            events
                .iter()
                .rev()
                .find(|e| {
                    e.kind == CHANGES
                        && e.card_id == node
                        && e.seq > selected
                        && !events.iter().any(|done| {
                            done.kind == "folder_attempt_published"
                                && done.card_id == node
                                && done.attempt >= e.attempt
                        })
                })
                .map(|e| e.attempt)
        });
        if let Some(attempt) = attempt
            && let Some(record) = records.get(&(node, attempt))
            && let Some(copy) = crate::run_folder::attempt_path(c, id, events, node, attempt)
        {
            found.push((copy, record.clone()));
        }
    }
    Ok((found, incomplete))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: PathBuf, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn record(base: &Path, work: &Path, skipped: &[PathBuf]) -> Record {
        let changes = crate::folder_snapshot::changes(base, work).unwrap();
        Record::of(work, &changes, skipped)
    }

    #[test]
    fn a_record_lists_the_copys_own_changes_and_folds_what_a_build_fills() {
        let dir = ahjo_testkit::fresh_dir("written-record");
        let (base, work) = (dir.join("base"), dir.join("work"));
        for copy in [&base, &work] {
            write(copy.join("same.txt"), "same");
            write(copy.join("edited.txt"), "before");
            write(copy.join("old/one.txt"), "1");
            write(copy.join("old/two.txt"), "2");
        }
        write(work.join("edited.txt"), "after!");
        write(work.join("a/b/c/d/e/deep.txt"), "deep");
        write(work.join(".cache/x"), "hidden");
        write(work.join("tmp/skipped.txt"), "never lands");
        write(work.join("node_modules/p/lib/a.js"), "a");
        write(work.join("node_modules/p/node_modules/q/b.js"), "bb");
        write(work.join("build/CACHEDIR.TAG"), "Signature");
        write(work.join("build/debug/app"), "bin");
        // Without the mark, `target` may be the step's own work.
        write(work.join("target/scene.glb"), "glb");
        fs::remove_dir_all(work.join("old")).unwrap();
        let record = record(&base, &work, &["tmp".into()]);
        let listed: Vec<_> = record
            .written
            .iter()
            .map(|w| (w.path.as_str(), w.files, w.size, w.folded.as_str()))
            .collect();
        assert_eq!(
            listed,
            [
                ("a/b/c/d/e/deep.txt", 0, 4, ""),
                ("build", 2, 12, "build output"),
                ("edited.txt", 0, 6, ""),
                ("node_modules", 2, 3, "dependencies"),
                ("target/scene.glb", 0, 3, ""),
            ]
        );
        assert_eq!(record.removed, ["old"]);
        assert!(!record.truncated);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_record_is_bounded_and_says_when_it_leaves_some_out() {
        let dir = ahjo_testkit::fresh_dir("written-bounded");
        let (base, work) = (dir.join("base"), dir.join("work"));
        fs::create_dir_all(&base).unwrap();
        for n in 0..=MOST {
            write(work.join(format!("{n:04}")), "x");
        }
        let record = record(&base, &work, &[]);
        assert_eq!(record.written.len(), MOST);
        assert!(record.truncated);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_file_a_later_step_removed_is_no_longer_written() {
        let file = |path: &str| WrittenFile {
            path: path.into(),
            size: 1,
            files: 0,
            more: false,
            folded: String::new(),
            copy: String::new(),
        };
        let mut folder = Folder::default();
        let first = Record {
            written: vec![file("notes/a.md"), file("b.md")],
            ..Record::default()
        };
        let second = Record {
            removed: vec!["notes".into()],
            ..Record::default()
        };
        folder.land(Path::new("/run"), &first);
        folder.land(Path::new("/run"), &second);
        let paths: Vec<_> = folder.files.values().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["/run/b.md"]);

        let third = Record {
            written: vec![file("b.md/part.md")],
            ..Record::default()
        };
        folder.land(Path::new("/run"), &third);
        let paths: Vec<_> = folder.files.values().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["/run/b.md/part.md"]);
    }

    #[test]
    fn a_removed_name_that_is_not_utf8_still_makes_a_record() {
        use std::os::unix::ffi::OsStrExt;
        let dir = ahjo_testkit::fresh_dir("written-not-utf8");
        let (base, work) = (dir.join("base"), dir.join("work"));
        write(base.join(std::ffi::OsStr::from_bytes(b"caf\xe9")), "x");
        fs::create_dir_all(&work).unwrap();
        let record = serde_json::to_value(record(&base, &work, &[])).unwrap();
        assert_eq!(record["removed"], serde_json::json!(["caf\u{fffd}"]));
        fs::remove_dir_all(dir).unwrap();
    }
}
