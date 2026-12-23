//! Paths and problems recorded by one run, without reading artifact contents.
use crate::{Coordinator, RunEvent};
use ahjo_relay_model::{EvidenceText, RunArtifact, RunBrief, RunEvidence, RunProblem, WrittenFile};
use serde_json::Value;
use std::{fs, io, path::Path};

impl Coordinator {
    /// Run `id`'s ledger, or `unknown_run` when there is no such run.
    pub(crate) fn run_events(&self, id: &str) -> Result<Vec<RunEvent>, crate::Error> {
        let unknown = || crate::Error::new("unknown_run", format!("run {id:?} not found"));
        self.ledger(id)
            .map_err(|error| {
                if error.kind() == io::ErrorKind::InvalidInput {
                    unknown()
                } else {
                    crate::error::io(error)
                }
            })?
            .read()
            .map_err(|error| {
                if error.code == "not_found" || error.code == "invalid_input" {
                    unknown()
                } else {
                    error
                }
            })
    }

    pub fn evidence(&self, id: &str, only: Option<&str>) -> Result<RunEvidence, crate::Error> {
        let events = self.run_events(id)?;
        let relay = self.frozen_relay(id)?;
        if let Some(step) = only
            && relay.step(step).is_none()
        {
            return Err(crate::Error::new(
                "not_found",
                format!("step {step:?} not found"),
            ));
        }
        let mut problems = Vec::new();
        let mut briefs = Vec::new();
        for event in &events {
            let origin = event
                .data
                .get("input_ref")
                .and_then(|v| v.get("origin"))
                .and_then(|v| v.get("card_id"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let blocked = event
                .data
                .get("blocked_card_id")
                .and_then(Value::as_str)
                .unwrap_or("");
            let related = only.is_none_or(|step| {
                event.card_id == step
                    || origin == step
                    || blocked == step
                    || event
                        .data
                        .get("open_dispatches")
                        .and_then(Value::as_array)
                        .is_some_and(|ds| {
                            ds.iter()
                                .any(|d| d.get("step_id").and_then(Value::as_str) == Some(step))
                        })
            });
            if !related {
                continue;
            }
            if event.kind == "seat_dispatch" {
                if let Some(path) = event
                    .data
                    .get("brief_path")
                    .and_then(Value::as_str)
                    .filter(|p| Path::new(p).is_absolute())
                {
                    briefs.push(RunBrief {
                        step_id: event.card_id.clone(),
                        seat_id: event.seat_id.clone(),
                        attempt: event.attempt,
                        dispatch_seq: event.seq,
                        path: path.into(),
                    });
                }
            } else if problem(event) {
                let reason = ["reason", "detail", "message"]
                    .iter()
                    .find_map(|key| {
                        event
                            .data
                            .get(*key)
                            .and_then(Value::as_str)
                            .filter(|s| !s.is_empty())
                    })
                    .unwrap_or("");
                problems.push(RunProblem {
                    seq: event.seq,
                    kind: event.kind.clone(),
                    card_id: if !origin.is_empty() {
                        origin
                    } else if !event.card_id.is_empty() {
                        &event.card_id
                    } else {
                        blocked
                    }
                    .into(),
                    gate_id: event.gate_id.clone(),
                    code: event
                        .data
                        .get("code")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    paths: ahjo_relay_model::named_paths(&EvidenceText::of(reason).text),
                    reason: EvidenceText::of(reason),
                });
            }
        }
        let mut files = Vec::new();
        let mut truncated = false;
        let root = self.inner.root.join("artifacts").join(id);
        for step in &relay.steps {
            if only.is_some_and(|id| id != step.id) {
                continue;
            }
            let dir = root.join(&step.id);
            walk(&dir, &step.id, 0, &mut files, &mut truncated).map_err(crate::error::io)?;
        }
        // What the run's agents wrote into its folder: a relay need not
        // declare a file for the user to find it.
        let mut written = Vec::new();
        if only.is_none()
            && let Some(first) = events.first()
            && let Some(cwd) = first.data.get("cwd").and_then(Value::as_str)
        {
            let ended = ended(&events);
            let repository = first.data.get("repository").and_then(Value::as_str);
            if repository.is_none_or(str::is_empty) {
                let (files, more) =
                    crate::run_written::written(self, id, &events, Path::new(cwd), ended.is_some())
                        .map_err(crate::error::io)?;
                written = files;
                truncated |= more;
            } else if let Some(started) = at(first) {
                // A checkout is the run's own, so its file times tell. A
                // finished run wrote nothing after it ended: what changed
                // later is another run's or the user's.
                let until = ended.and_then(at).map(|at| at + SETTLE);
                changed(Path::new(cwd), started, until, 0, &mut written);
            }
        }
        Ok(RunEvidence {
            run_id: id.into(),
            problems,
            briefs,
            files,
            written,
            truncated,
        })
    }
}
/// The event that ended the run, unless it goes on or was taken up again.
fn ended(events: &[RunEvent]) -> Option<&RunEvent> {
    events
        .iter()
        .rev()
        .find(|e| {
            matches!(
                e.kind.as_str(),
                "run_started"
                    | "run_resumed"
                    | "run_succeeded"
                    | "run_failed"
                    | "run_picked"
                    | "run_canceled"
            )
        })
        .filter(|e| !matches!(e.kind.as_str(), "run_started" | "run_resumed"))
}
/// When `event` was written.
fn at(event: &RunEvent) -> Option<std::time::SystemTime> {
    let format = &time::format_description::well_known::Rfc3339;
    time::OffsetDateTime::parse(&event.timestamp, format)
        .ok()
        .map(Into::into)
}
fn problem(event: &RunEvent) -> bool {
    match event.kind.as_str() {
        "run_blocked" | "run_failed" | "error" | "judge_attempt_failed" | "seat_failed" => true,
        "gate_verdict" | "gate_kind_result" => {
            event.data.get("verdict").and_then(Value::as_str) == Some("fail")
        }
        "seat_result" => event
            .data
            .get("status")
            .and_then(Value::as_str)
            .is_some_and(|s| s != "ok"),
        _ => false,
    }
}
/// How long after a run ends a file it wrote may still be landing.
const SETTLE: std::time::Duration = std::time::Duration::from_secs(5);

/// Files under `dir` changed since `since` (and before `until`, when the
/// run has ended), leaving out hidden ones (a checkout's .git among them),
/// a few levels deep and at most a page.
fn changed(
    dir: &Path,
    since: std::time::SystemTime,
    until: Option<std::time::SystemTime>,
    depth: usize,
    out: &mut Vec<WrittenFile>,
) {
    const MOST: usize = 200;
    if depth > 4 || out.len() >= MOST {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if out.len() >= MOST || entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let folded = if kind.is_dir() {
            folded(&entry.path())
        } else {
            None
        };
        if let Some(folded) = folded {
            let (mut files, mut size, mut seen) = (0, 0, 0);
            count_changed(
                &entry.path(),
                since,
                until,
                &mut seen,
                &mut files,
                &mut size,
            );
            if files > 0 {
                out.push(WrittenFile {
                    path: entry.path().to_string_lossy().into_owned(),
                    size,
                    files,
                    more: seen > COUNTED_MOST,
                    folded: folded.to_owned(),
                    copy: String::new(),
                });
            }
        } else if kind.is_dir() {
            changed(&entry.path(), since, until, depth + 1, out);
        } else if kind.is_file()
            && let Ok(meta) = entry.metadata()
            && meta
                .modified()
                .is_ok_and(|m| m >= since && until.is_none_or(|end| m <= end))
        {
            out.push(WrittenFile {
                path: entry.path().to_string_lossy().into_owned(),
                size: meta.len(),
                files: 0,
                more: false,
                folded: String::new(),
                copy: String::new(),
            });
        }
    }
}

/// Folders a package manager or a build fills: what changed under one is
/// counted, not listed, so a run that installed its dependencies still
/// shows the files it wrote itself (ahjo-k8fg.6).
/// Folders that hold installed dependencies by their name alone.
const DEPENDENCIES: [&str; 4] = ["node_modules", "bower_components", "site-packages", "venv"];

/// What `dir` holds when it folds into one entry: installed dependencies,
/// or build output by the folder's own mark. A folder named `target` or
/// `vendor` may be the run's own work, so only `CACHEDIR.TAG` (which Cargo
/// writes into its `target`) or Python's `__pycache__` makes one build
/// output.
pub(crate) fn folded(dir: &Path) -> Option<&'static str> {
    let name = dir.file_name()?.to_string_lossy();
    if DEPENDENCIES.contains(&name.as_ref()) {
        Some("dependencies")
    } else if name == "__pycache__" || dir.join("CACHEDIR.TAG").is_file() {
        Some("build output")
    } else {
        None
    }
}

/// How many entries a folded folder's count looks at, at most.
const COUNTED_MOST: usize = 200_000;

/// Counts the files under `dir` changed in the window, into `files` and
/// their bytes into `size`; it looks at no more than a bounded number of
/// entries in all.
fn count_changed(
    dir: &Path,
    since: std::time::SystemTime,
    until: Option<std::time::SystemTime>,
    seen: &mut usize,
    files: &mut u64,
    size: &mut u64,
) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        *seen += 1;
        if *seen > COUNTED_MOST {
            return;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            count_changed(&entry.path(), since, until, seen, files, size);
        } else if kind.is_file()
            && let Ok(meta) = entry.metadata()
            && meta
                .modified()
                .is_ok_and(|m| m >= since && until.is_none_or(|end| m <= end))
        {
            *files += 1;
            *size += meta.len();
        }
    }
}
fn walk(
    dir: &Path,
    node: &str,
    depth: usize,
    files: &mut Vec<RunArtifact>,
    truncated: &mut bool,
) -> io::Result<()> {
    if depth > 16 {
        *truncated = true;
        return Ok(());
    }
    match fs::symlink_metadata(dir) {
        Ok(meta) if meta.file_type().is_symlink() => return Ok(()),
        Ok(_) => (),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
    };
    let mut entries = entries.collect::<Result<Vec<_>, _>>()?;
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        if files.len() >= 500 {
            *truncated = true;
            break;
        }
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with(".capture-") || name == ".outputs-backup" {
            continue;
        }
        if entry.file_type()?.is_symlink() {
            continue;
        }
        let metadata = entry.metadata()?;
        if metadata.is_dir() {
            walk(&entry.path(), node, depth + 1, files, truncated)?;
        } else if metadata.is_file() {
            let path = entry.path().canonicalize()?;
            files.push(RunArtifact {
                step_id: node.into(),
                path: path.to_string_lossy().into_owned(),
                size: metadata.len(),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    /// Build a world run_8eb1c…: an `npm install` in the run folder put
    /// thousands of files before the run's own, which the page cap then
    /// cut off.
    #[test]
    fn a_dependency_folder_is_one_counted_entry_and_the_runs_own_files_still_show() {
        let dir = ahjo_testkit::fresh_dir("written-folded");
        for package in 0..30 {
            let folder = dir.join(format!("node_modules/pkg{package}/lib"));
            fs::create_dir_all(&folder).unwrap();
            for file in 0..10 {
                fs::write(folder.join(format!("{file}.js")), "x").unwrap();
            }
        }
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(dir.join("src/world.js"), "world").unwrap();
        // A build's own folder marks itself; a `target` without the mark
        // may be the run's work and shows file by file.
        fs::create_dir_all(dir.join("build/debug")).unwrap();
        fs::write(dir.join("build/CACHEDIR.TAG"), "Signature").unwrap();
        fs::write(dir.join("build/debug/app"), "bin").unwrap();
        fs::create_dir_all(dir.join("target")).unwrap();
        fs::write(dir.join("target/scene.glb"), "glb").unwrap();
        let mut written = Vec::new();
        changed(
            &dir,
            SystemTime::now() - Duration::from_secs(60),
            None,
            0,
            &mut written,
        );
        let listed: Vec<_> = written
            .iter()
            .map(|w| (w.path.as_str(), w.files, w.size, w.folded.as_str()))
            .collect();
        assert_eq!(
            listed,
            [
                (dir.join("build").to_str().unwrap(), 2, 12, "build output"),
                (
                    dir.join("node_modules").to_str().unwrap(),
                    300,
                    300,
                    "dependencies"
                ),
                (dir.join("src/world.js").to_str().unwrap(), 0, 5, ""),
                (dir.join("target/scene.glb").to_str().unwrap(), 0, 3, ""),
            ]
        );
        assert!(written.iter().all(|w| !w.more));
    }

    #[test]
    fn lists_files_written_since_the_start_and_leaves_hidden_ones_out() {
        let dir = ahjo_testkit::fresh_dir("written");
        fs::create_dir_all(dir.join("notes")).unwrap();
        fs::create_dir_all(dir.join(".git")).unwrap();
        fs::write(dir.join("plan.txt"), "plan").unwrap();
        fs::write(dir.join("notes/review.txt"), "ok").unwrap();
        fs::write(dir.join(".git/HEAD"), "ref").unwrap();
        let started = SystemTime::now() - Duration::from_secs(60);
        let mut written = Vec::new();
        changed(&dir, started, None, 0, &mut written);
        let paths: Vec<_> = written.iter().map(|w| w.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                dir.join("notes/review.txt").to_str().unwrap(),
                dir.join("plan.txt").to_str().unwrap()
            ]
        );
        let mut later = Vec::new();
        changed(
            &dir,
            SystemTime::now() + Duration::from_secs(60),
            None,
            0,
            &mut later,
        );
        assert!(later.is_empty());
        // A run that ended before the files were written did not write them.
        let mut ended = Vec::new();
        changed(
            &dir,
            started,
            Some(SystemTime::now() - Duration::from_secs(30)),
            0,
            &mut ended,
        );
        assert!(ended.is_empty());
    }
}
