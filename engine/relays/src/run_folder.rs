//! A stable folder per step and snapshots of its publishable attempts.
use crate::coordinator::Control;
use crate::run_worker::{append_live, event};
use crate::{Coordinator, RunEvent};
use ahjo_relay_model::{PublicOrigin, Relay};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::{fs, io};

const COPY: &str = "folder_attempt_started";
/// A copy of the run folder left out the paths the folder declares.
const SKIPPED: &str = "folder_skipped";
const PENDING: &str = "folder_verdict_pending";
pub(crate) const CONFLICT: &str = "folder_workspace_conflict";

/// Why publishing an attempt failed. A run folder changed under the attempt
/// blocks the run until those changes are undone, so the reason says so.
/// Another path in the way (`AlreadyExists`) is a conflict too, without
/// that hint.
fn publish_error(c: &Coordinator, id: &str, attempt: &str, error: &io::Error) -> io::Error {
    let listed = listed(c, id, error);
    if crate::folder_snapshot::folder_changed(error) {
        io::Error::other(format!(
            "{CONFLICT}: publishing {attempt}: {error}{listed}. Put the run folder back as the attempt found it, then resume the run"
        ))
    } else if error.kind() == io::ErrorKind::AlreadyExists {
        io::Error::other(format!("{CONFLICT}: publishing {attempt}: {error}"))
    } else {
        io::Error::other(format!(
            "folder_workspace_publish_failed: publishing {attempt}: {error}"
        ))
    }
}

/// Marks `holder`'s folders as copies of the run folder `source`. One that may
/// stand for a private folder is not copied: a session in the copy could not
/// be known for a private one.
fn mark(holder: &Path, source: &Path) -> io::Result<()> {
    ahjo_node_kit::copied::mark(holder, source).map_err(|error| {
        let why = format!("the run folder was not copied, as it is not known whether it stands for a private one: {error}");
        io::Error::new(error.kind(), why)
    })
}

/// Copying the run folder for an attempt, which refuses a folder changing
/// under the copy.
fn copied(c: &Coordinator, id: &str, result: io::Result<()>) -> io::Result<()> {
    result.map_err(|error| match listed(c, id, &error) {
        listed if listed.is_empty() => error,
        listed => io::Error::new(error.kind(), format!("{error}{listed}")),
    })
}

/// Keeps every path the run folder changed at, when `error` says it changed,
/// for `ahjo run show` ([`Coordinator::changed_paths`]), and says so when
/// the error names only some of them. Any other error forgets an earlier
/// list.
fn listed(c: &Coordinator, id: &str, error: &io::Error) -> String {
    let Some(paths) = crate::folder_snapshot::changed_paths(error) else {
        return match forget_changes(c, id) {
            Ok(()) => String::new(),
            Err(error) => {
                format!(" (forgetting the paths an earlier block listed failed: {error})")
            }
        };
    };
    let every: String = paths.iter().map(|p| format!("{}\n", p.display())).collect();
    let kept =
        fs::create_dir_all(run_dir(c, id)).and_then(|()| fs::write(changed_list(c, id), every));
    match kept {
        Err(error) => format!(" (keeping the list of changed paths failed: {error})"),
        Ok(()) if paths.len() <= crate::folder_snapshot::NAMED_PATHS => String::new(),
        Ok(()) => format!(" (`ahjo run show {id} --changed` lists all of them)"),
    }
}

/// Where the paths a run folder last changed at are kept.
fn changed_list(c: &Coordinator, id: &str) -> PathBuf {
    run_dir(c, id).join("changed_paths")
}

/// Moves each blocked run's changed paths from where a build of
/// 2026-12-01 kept them (`changed`) to where they are kept now, once, as
/// the node starts.
/// A run whose list will not move is set aside in `refused` with why.
pub(crate) fn upgrade(root: &Path, refused: &mut BTreeMap<String, String>) {
    let folder = root.join("folder-attempts");
    let runs = match fs::read_dir(&folder) {
        Ok(runs) => runs,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return,
        Err(error) => {
            eprintln!("ahjo: {} could not be listed: {error}", folder.display());
            return;
        }
    };
    for run in runs.filter_map(Result::ok) {
        let old = run.path().join("changed");
        if !old.is_file() {
            continue;
        }
        let new = run.path().join("changed_paths");
        let moved = if new.exists() {
            // Written since by this build: the older list is stale.
            fs::remove_file(&old)
        } else {
            fs::rename(&old, &new)
        };
        if let Err(error) = moved {
            let id = run.file_name().to_string_lossy().into_owned();
            let reason = format!(
                "its list of changed paths, folder-attempts/{id}/changed, could not be moved ({}). \
                 Make it movable, then restart the node",
                error.kind()
            );
            eprintln!("ahjo: run {id}: {reason} ({error})");
            refused.entry(id).or_insert(reason);
        }
    }
}

/// Forgets the paths a run folder changed at, as the run goes on.
pub(crate) fn forget_changes(c: &Coordinator, id: &str) -> io::Result<()> {
    match fs::remove_file(changed_list(c, id)) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    }
}

impl Coordinator {
    /// How many paths the run folder changed at under the attempt that
    /// blocked run `id`, and the first ten of them, relative to the folder
    /// (as its block reason names them), or `every` one; none when none did.
    pub fn changed_paths(&self, id: &str, every: bool) -> io::Result<(usize, Vec<String>)> {
        let list = match fs::read_to_string(changed_list(self, id)) {
            Ok(list) => list,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((0, Vec::new())),
            Err(error) => return Err(error),
        };
        let paths: Vec<String> = list.lines().map(str::to_owned).collect();
        let count = paths.len();
        let shown = if every {
            count
        } else {
            crate::folder_snapshot::NAMED_PATHS
        };
        Ok((count, paths.into_iter().take(shown).collect()))
    }
}

fn run_dir(c: &Coordinator, id: &str) -> PathBuf {
    c.inner.root.join("folder-attempts").join(id)
}

fn attempt_dir(c: &Coordinator, id: &str, node: &str, attempt: i64) -> PathBuf {
    step_dir(c, id, node).join(attempt.to_string())
}

fn step_dir(c: &Coordinator, id: &str, node: &str) -> PathBuf {
    run_dir(c, id).join(hex::encode(Sha256::digest(node.as_bytes())))
}

/// What a step's copy of `workspace` leaves out and its landing never
/// touches: the coordinator's own state when it lies inside, and the paths
/// the folder declares ([`crate::folder_skip`]) as the run first read them.
fn excluded(c: &Coordinator, id: &str, workspace: &Path) -> io::Result<Vec<PathBuf>> {
    excluding(c, id, workspace, false)
}

/// [`excluded`], reading the declaration when `first_copy` is the run's
/// first copy and the run has not kept one yet.
fn excluding(
    c: &Coordinator,
    id: &str,
    workspace: &Path,
    first_copy: bool,
) -> io::Result<Vec<PathBuf>> {
    let state = c.inner.root.canonicalize()?;
    if state == workspace {
        return Err(io::Error::other(
            "a retrying step cannot use the coordinator's state directory as its run folder",
        ));
    }
    let skip = skipped(c, id, workspace, first_copy)?;
    Ok(state
        .starts_with(workspace)
        .then_some(state)
        .into_iter()
        .chain(skip.paths.iter().map(|path| workspace.join(path)))
        .collect())
}

/// The paths the run folder declared when the run first copied it, with
/// their size then. Kept in the run's state so that an edit of the
/// declaration during the run (a step may land one) cannot change what
/// landing, recovery or cleanup leave alone halfway through. Only a copy
/// reads the declaration: a run whose copies were made before it kept one
/// (an older build made them) skips nothing until it ends.
fn skipped(
    c: &Coordinator,
    id: &str,
    workspace: &Path,
    copying: bool,
) -> io::Result<crate::folder_skip::Frozen> {
    if let Some(kept) = frozen(c, id)? {
        return Ok(kept);
    }
    if !copying {
        return Ok(crate::folder_skip::Frozen::default());
    }
    let path = run_dir(c, id).join("skip.json");
    let paths = crate::folder_skip::declared(workspace)
        .map_err(|error| io::Error::new(error.kind(), format!("folder_skip_invalid: {error}")))?;
    let (bytes, files) = crate::folder_skip::size(workspace, &paths);
    let frozen = crate::folder_skip::Frozen {
        paths,
        bytes,
        files,
    };
    fs::create_dir_all(run_dir(c, id))?;
    let next = path.with_extension("next");
    fs::write(
        &next,
        serde_json::to_vec(&frozen).map_err(io::Error::other)?,
    )?;
    fs::File::open(&next)?.sync_all()?;
    fs::rename(next, path)?;
    Ok(frozen)
}

/// What [`skipped`] kept of the run folder's declaration, if it has yet.
fn frozen(c: &Coordinator, id: &str) -> io::Result<Option<crate::folder_skip::Frozen>> {
    match fs::read(run_dir(c, id).join("skip.json")) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(io::Error::other),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// The declared paths inside a step's own copy at `work`, so that bringing
/// other steps' landings into it keeps what the step made there.
fn skipped_in(c: &Coordinator, id: &str, source: &Path, work: &Path) -> io::Result<Vec<PathBuf>> {
    Ok(skipped(c, id, source, false)?
        .paths
        .iter()
        .map(|path| work.join(path))
        .collect())
}

/// Says in the run what a copy of the folder left out, and how large it
/// was, when the folder declares paths to skip.
fn record_skipped(
    c: &Coordinator,
    id: &str,
    control: &Control,
    (node, attempt): (&str, i64),
    workspace: &Path,
) -> io::Result<()> {
    let crate::folder_skip::Frozen {
        paths,
        bytes,
        files,
    } = skipped(c, id, workspace, false)?;
    if paths.is_empty() {
        return Ok(());
    }
    let names: Vec<String> = paths.iter().map(|p| p.display().to_string()).collect();
    let detail = format!(
        "the copy left out {} ({}{}, {files} files), as {} declares",
        names.join(", "),
        if files >= crate::folder_skip::COUNTED {
            "over "
        } else {
            ""
        },
        crate::folder_skip::bytes_text(bytes),
        crate::folder_skip::FILE
    );
    append_live(
        c,
        id,
        control,
        event(
            SKIPPED,
            node,
            attempt,
            json!({"paths": names, "bytes": bytes, "files": files, "detail": detail}),
        ),
    )?;
    Ok(())
}

pub(crate) fn prepare(
    c: &Coordinator,
    id: &str,
    (relay, review): (&Relay, bool),
    workspace: &Path,
    control: &Control,
    node: &str,
    attempt: i64,
) -> io::Result<PathBuf> {
    let gates = if review {
        crate::run_workspace::review_gates(relay, node)
    } else {
        Vec::new()
    };
    let _workspace = c.inner.folder_workspace.lock().unwrap();
    let source = workspace.canonicalize()?;
    // The run's first copy: no step has a copy of the folder yet.
    let first_copy = !run_dir(c, id).exists();
    let excluded = excluding(c, id, &source, first_copy)?;
    let step = step_dir(c, id, node);
    let work = step.join("work");
    let baseline = step.join("base");
    let dir = attempt_dir(c, id, node, attempt);
    fs::create_dir_all(&step)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&step, fs::Permissions::from_mode(0o700))?;
    }
    // Before any session works in a copy: one of a private folder is private.
    mark(&step, &source)?;
    if dir.exists() {
        mark(&dir, &source)?;
        let events = c.ledger(id)?.read().map_err(crate::error::to_io)?;
        if events
            .iter()
            .any(|e| e.kind == COPY && e.card_id == node && e.attempt == attempt)
        {
            return Ok(if work.exists() {
                work
            } else {
                dir.join("work")
            });
        }
        crate::kept_copy::remove_tree(&dir)?;
    }
    if baseline.exists() && !work.exists() {
        crate::kept_copy::remove_tree(&baseline)?;
    }
    if !baseline.exists() {
        let staged_base = step.join(".initial-base");
        let staged_work = step.join(".initial-work");
        crate::kept_copy::remove_tree(&staged_base)?;
        crate::kept_copy::remove_tree(&staged_work)?;
        if work.exists() {
            // The previous publication left the live process in this directory.
            // Apply subsequent changes from other steps without attributing stale
            // files in the live workspace to this new round.
            let checkpoint = step.join("checkpoint");
            let incoming = step.join(".incoming");
            if !checkpoint.exists() {
                return Err(io::Error::other(
                    "the step's previous workspace checkpoint is missing",
                ));
            }
            if !incoming.exists() {
                copied(
                    c,
                    id,
                    crate::folder_snapshot::snapshot(&source, &incoming, &excluded),
                )?;
            }
            let own = skipped_in(c, id, &source, &work)?;
            crate::folder_snapshot::publish_changes(&work, &incoming, &checkpoint, &own).map_err(
                |error| io::Error::other(format!("{CONFLICT}: updating {node} workspace: {error}")),
            )?;
            record_skipped(c, id, control, (node, attempt), &source)?;
            fs::rename(&incoming, &baseline)?;
            crate::kept_copy::remove_tree(&checkpoint)?;
            crate::kept_copy::remove_tree(&checkpoint.with_extension("publication"))?;
        } else {
            copied(
                c,
                id,
                crate::folder_snapshot::prepare(&source, &staged_work, &staged_base, &excluded),
            )?;
            fs::rename(staged_base, &baseline)?;
            fs::rename(staged_work, &work)?;
            record_skipped(c, id, control, (node, attempt), &source)?;
        }
    }
    fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    }
    mark(&dir, &source)?;
    crate::folder_snapshot::snapshot(&baseline, &dir.join("base"), &[])?;
    if !gates.is_empty()
        && !append_live(
            c,
            id,
            control,
            event(COPY, node, attempt, json!({"source":source,"gates":gates})),
        )?
    {
        crate::kept_copy::remove_tree(&dir)?;
        return Err(io::Error::new(io::ErrorKind::Interrupted, "run canceled"));
    }
    Ok(work)
}

/// Seal the completed attempt before a gate can examine or select it.
pub(crate) fn snapshot(
    c: &Coordinator,
    id: &str,
    control: &Control,
    node: &str,
    attempt: i64,
) -> io::Result<()> {
    let _workspace = c.inner.folder_workspace.lock().unwrap();
    let events = c.ledger(id)?.read().map_err(crate::error::to_io)?;
    let recorded = events
        .iter()
        .any(|e| e.kind == COPY && e.card_id == node && e.attempt == attempt);
    let dir = attempt_dir(c, id, node, attempt);
    if !recorded && !dir.join("base").exists() {
        return Ok(());
    }
    let target = dir.join("work");
    if !target.exists() {
        let stage = dir.join(".snapshot");
        if stage.exists() {
            crate::kept_copy::remove_tree(&stage)?;
        }
        crate::folder_snapshot::snapshot(&step_dir(c, id, node).join("work"), &stage, &[])?;
        if control.canceled.load(Ordering::Acquire) || control.stopping.load(Ordering::Acquire) {
            crate::kept_copy::remove_tree(&stage)?;
            return Err(io::Error::new(io::ErrorKind::Interrupted, "run canceled"));
        }
        fs::rename(stage, &target)?;
    }
    // Kept once per attempt; a restart between the seal and this record
    // comes back here, and an attempt that landed has no copies left.
    let base = dir.join("base");
    let kept = events.iter().any(|e| {
        e.kind == crate::run_written::CHANGES && e.card_id == node && e.attempt == attempt
    });
    let changes = if (kept && recorded) || !base.exists() {
        None
    } else {
        Some(crate::folder_snapshot::changes(&base, &target)?)
    };
    if !recorded {
        if changes.as_ref().is_some_and(|changes| changes.none) {
            checkpoint_work(c, id, node)?;
            crate::kept_copy::remove_tree(&step_dir(c, id, node).join("base"))?;
            crate::kept_copy::remove_tree(&dir)?;
            return Ok(());
        }
        let source = events
            .first()
            .and_then(|event| event.data.get("cwd"))
            .and_then(Value::as_str)
            .ok_or_else(|| io::Error::other("the run folder is missing"))?;
        if !append_live(
            c,
            id,
            control,
            event(COPY, node, attempt, json!({"source":source,"gates":[]})),
        )? {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "run canceled"));
        }
    }
    if let Some(changes) = changes.filter(|changes| !kept && !changes.none) {
        let skipped = frozen(c, id)?.unwrap_or_default().paths;
        let record = crate::run_written::Record::of(&target, &changes, &skipped);
        let data = serde_json::to_value(record).map_err(io::Error::other)?;
        let changed = event(crate::run_written::CHANGES, node, attempt, data);
        if !append_live(c, id, control, changed)? {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "run canceled"));
        }
    }
    Ok(())
}

/// Whether the attempt finished and its copy is kept.
pub(crate) fn sealed(c: &Coordinator, id: &str, node: &str, attempt: i64) -> bool {
    attempt_dir(c, id, node, attempt).join("work").exists()
}

/// What an attempt that has not finished changed in its copy so far, which
/// may be nothing, with where the copy is; none when it has no copy.
pub(crate) fn unfinished(
    c: &Coordinator,
    id: &str,
    node: &str,
    attempt: i64,
) -> io::Result<Option<(PathBuf, crate::run_written::Record)>> {
    let dir = attempt_dir(c, id, node, attempt);
    let sealed = dir.join("work");
    let work = if sealed.exists() {
        sealed
    } else {
        step_dir(c, id, node).join("work")
    };
    let base = dir.join("base");
    if !base.exists() || !work.exists() {
        return Ok(None);
    }
    let changes = crate::folder_snapshot::changes(&base, &work)?;
    let skipped = frozen(c, id)?.unwrap_or_default().paths;
    let record = crate::run_written::Record::of(&work, &changes, &skipped);
    Ok(Some((work, record)))
}

/// A judge's folder is its own: what it wrote there (a critic's notes and
/// frames) is never published, so it can neither reach the run folder nor
/// block publishing the attempt it reviewed. The run folder as the judge's
/// attempt found it becomes its checkpoint, so the judge's next visit brings
/// in what the run folder gained since and keeps the judge's own files.
pub(crate) fn keep_judge_files(
    c: &Coordinator,
    id: &str,
    node: &str,
    attempt: i64,
) -> io::Result<()> {
    let _workspace = c.inner.folder_workspace.lock().unwrap();
    let step = step_dir(c, id, node);
    let dir = attempt_dir(c, id, node, attempt);
    let found = dir.join("base");
    if !step.join("work").exists() || !found.exists() {
        // Already kept, or a run started before stable workspaces.
        return Ok(());
    }
    let checkpoint = step.join("checkpoint");
    crate::kept_copy::remove_tree(&checkpoint.with_extension("publication"))?;
    crate::kept_copy::remove_tree(&checkpoint)?;
    fs::rename(found, &checkpoint)?;
    crate::kept_copy::remove_tree(&step.join("base"))?;
    crate::kept_copy::remove_tree(&dir)
}

/// Whether this attempt has a durable unreviewed publication to finish.
pub(crate) fn unreviewed(c: &Coordinator, id: &str, node: &str, attempt: i64) -> io::Result<bool> {
    let events = c.ledger(id)?.read().map_err(crate::error::to_io)?;
    Ok(events.iter().any(|event| {
        event.kind == COPY
            && event.card_id == node
            && event.attempt == attempt
            && event
                .data
                .get("gates")
                .and_then(Value::as_array)
                .is_some_and(Vec::is_empty)
    }))
}

/// Publish a step that has no gate selecting one of its attempts.
pub(crate) fn publish_unreviewed(
    c: &Coordinator,
    id: &str,
    control: &Control,
    node: &str,
    attempt: i64,
) -> io::Result<()> {
    snapshot(c, id, control, node, attempt)?;
    let _workspace = c.inner.folder_workspace.lock().unwrap();
    let events = c.ledger(id)?.read().map_err(crate::error::to_io)?;
    let Some(start) = events
        .iter()
        .find(|e| e.kind == COPY && e.card_id == node && e.attempt == attempt)
    else {
        return Ok(());
    };
    if start
        .data
        .get("gates")
        .and_then(Value::as_array)
        .is_some_and(|gates| !gates.is_empty())
    {
        return Ok(());
    }
    let done = events
        .iter()
        .any(|e| e.kind == "folder_attempt_published" && e.card_id == node && e.attempt == attempt);
    if !done {
        let _done = control.done.lock().unwrap();
        if control.canceled.load(Ordering::Acquire) || control.stopping.load(Ordering::Acquire) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "run canceled"));
        }
        let source = start
            .data
            .get("source")
            .and_then(Value::as_str)
            .ok_or_else(|| io::Error::other("the attempt's run folder is missing"))?;
        let source = Path::new(source);
        let dir = attempt_dir(c, id, node, attempt);
        crate::folder_snapshot::publish_changes(
            source,
            &dir.join("work"),
            &dir.join("base"),
            &excluded(c, id, source)?,
        )
        .map_err(|error| publish_error(c, id, &format!("{node} attempt {attempt}"), &error))?;
        checkpoint_work(c, id, node)?;
        c.append(
            id,
            event("folder_attempt_published", node, attempt, json!({})),
        )?;
    }
    if !events
        .iter()
        .any(|e| e.kind == COPY && e.card_id == node && e.seq > start.seq)
    {
        crate::kept_copy::remove_tree(&step_dir(c, id, node).join("base"))?;
    }
    Ok(())
}

pub(crate) fn attempt_path(
    c: &Coordinator,
    id: &str,
    events: &[RunEvent],
    node: &str,
    attempt: i64,
) -> Option<PathBuf> {
    events
        .iter()
        .any(|e| e.kind == COPY && e.card_id == node && e.attempt == attempt)
        .then(|| attempt_dir(c, id, node, attempt).join("work"))
}

pub(crate) fn last_selection(events: &[RunEvent], node: &str) -> u64 {
    latest_selection(events, node).map_or(0, |e| e.seq)
}

fn latest_selection<'a>(events: &'a [RunEvent], node: &str) -> Option<&'a RunEvent> {
    events.iter().rev().find(|e| {
        e.kind == "gate_verdict"
            && e.data.get("folder_step_id").and_then(Value::as_str) == Some(node)
    })
}

/// A pass at a gate that could send this attempt back selects it. A best
/// pick names its selection explicitly, regardless of the verdict it had.
pub(crate) fn record_verdict(
    c: &Coordinator,
    id: &str,
    control: &Control,
    events: &[RunEvent],
    mut verdict: RunEvent,
) -> io::Result<()> {
    if verdict.kind == "gate_verdict"
        && verdict.data.get("route_port").and_then(Value::as_str) == Some("pass")
    {
        let reference = verdict
            .data
            .get("pick")
            .map(|pick| (pick, "step_id"))
            .or_else(|| {
                verdict
                    .data
                    .get("input_ref")
                    .and_then(|input| input.get("origin"))
                    .map(|origin| (origin, "card_id"))
            });
        if let Some((reference, identity)) = reference
            && let Some(node) = reference.get(identity).and_then(Value::as_str)
            && let Some(attempt) = reference.get("attempt").and_then(Value::as_i64)
            && let Some(copy) = events.iter().rev().find(|e| {
                e.kind == COPY
                    && e.card_id == node
                    && e.attempt == attempt
                    && e.data
                        .get("gates")
                        .and_then(Value::as_array)
                        .is_some_and(|gates| {
                            gates
                                .iter()
                                .any(|gate| gate.as_str() == Some(&verdict.gate_id))
                        })
            })
            && copy.seq > last_selection(events, node)
        {
            verdict.kind = PENDING.into();
            verdict
                .data
                .insert("folder_attempt_seq".into(), copy.seq.into());
            verdict
                .data
                .insert("folder_step_id".into(), copy.card_id.clone().into());
        }
    }
    append_live(c, id, control, verdict).map(|_| ())
}

pub(crate) fn pending(events: &[RunEvent]) -> Option<&RunEvent> {
    events.iter().find(|e| {
        e.kind == PENDING
            && !events.iter().any(|f| {
                f.kind == "gate_verdict"
                    && f.data.get("folder_verdict_seq").and_then(Value::as_u64) == Some(e.seq)
            })
    })
}

fn selection<'a>(
    events: &'a [RunEvent],
    verdict: &RunEvent,
) -> io::Result<(&'a RunEvent, PathBuf)> {
    let copy = events
        .iter()
        .find(|e| {
            e.kind == COPY
                && Some(e.seq)
                    == verdict
                        .data
                        .get("folder_attempt_seq")
                        .and_then(Value::as_u64)
        })
        .ok_or_else(|| io::Error::other("the selected attempt's folder record is missing"))?;
    let source = copy
        .data
        .get("source")
        .and_then(Value::as_str)
        .ok_or_else(|| io::Error::other("the selected attempt's run folder is missing"))?;
    Ok((copy, PathBuf::from(source)))
}

/// Publish at the scheduler boundary after all active steps have settled.
/// The pending verdict survives a refusal or a stopped coordinator.
pub(crate) fn settle(
    c: &Coordinator,
    id: &str,
    workspace: &Path,
    control: &Control,
    events: &[RunEvent],
    pending: &RunEvent,
) -> io::Result<()> {
    let _workspace = c.inner.folder_workspace.lock().unwrap();
    let done = control.done.lock().unwrap();
    if control.canceled.load(Ordering::Acquire) || control.stopping.load(Ordering::Acquire) {
        return Ok(());
    }
    let (copy, source) = selection(events, pending)?;
    let prior = latest_selection(events, &copy.card_id).filter(|prior| prior.seq > copy.seq);
    if prior.is_some_and(|prior| {
        prior.data.get("folder_attempt_seq") != pending.data.get("folder_attempt_seq")
    }) {
        return Err(io::Error::other(format!(
            "{CONFLICT}: another gate already selected a different attempt of {}",
            copy.card_id
        )));
    }
    if prior.is_none() && workspace.canonicalize().ok().as_ref() != Some(&source) {
        return Err(io::Error::other(format!(
            "{CONFLICT}: run folder {} changed location before publishing {}",
            workspace.display(),
            copy.card_id,
        )));
    }
    if prior.is_none() {
        let dir = attempt_dir(c, id, &copy.card_id, copy.attempt);
        crate::folder_snapshot::publish(
            &source,
            &dir.join("work"),
            &dir.join("base"),
            &excluded(c, id, &source)?,
        )
        .map_err(|error| {
            publish_error(
                c,
                id,
                &format!("{} attempt {}", copy.card_id, copy.attempt),
                &error,
            )
        })?;
    }
    if prior.is_none() {
        checkpoint_work(c, id, &copy.card_id)?;
    }
    let mut verdict = pending.clone();
    verdict.seq = 0;
    verdict.kind = "gate_verdict".into();
    verdict
        .data
        .insert("folder_verdict_seq".into(), pending.seq.into());
    if prior.is_some() {
        // A second gate can pass the copy that already landed. Only the
        // first accepting verdict advances the step's snapshot boundary.
        verdict.data.remove("folder_step_id");
    }
    c.append(id, verdict)?;
    drop(done);
    if prior.is_none() {
        discard_selected(c, id, &copy.card_id, events)?;
        crate::kept_copy::remove_tree(&step_dir(c, id, &copy.card_id).join("base"))?;
    }
    Ok(())
}

/// Remember the live cwd at the publication boundary for a later visit.
fn checkpoint_work(c: &Coordinator, id: &str, node: &str) -> io::Result<()> {
    let step = step_dir(c, id, node);
    let checkpoint = step.join("checkpoint");
    let staged = step.join(".checkpoint");
    if !step.join("work").exists() {
        // A run started before stable workspaces used an attempt directory.
        return Ok(());
    }
    crate::kept_copy::remove_tree(&checkpoint.with_extension("publication"))?;
    crate::kept_copy::remove_tree(&staged)?;
    crate::folder_snapshot::snapshot(&step.join("work"), &staged, &[])?;
    crate::kept_copy::remove_tree(&checkpoint)?;
    fs::rename(staged, checkpoint)
}

fn discard_selected(c: &Coordinator, id: &str, node: &str, events: &[RunEvent]) -> io::Result<()> {
    for copy in events
        .iter()
        .filter(|e| e.kind == COPY && e.card_id == node)
    {
        crate::kept_copy::remove_tree(&attempt_dir(c, id, node, copy.attempt))?;
    }
    Ok(())
}

/// Replay cleanup if the verdict was recorded just before a shutdown.
pub(crate) fn recover(c: &Coordinator, id: &str, events: &[RunEvent]) -> io::Result<()> {
    for verdict in events.iter().filter(|e| e.kind == "gate_verdict") {
        if let Some(node) = verdict.data.get("folder_step_id").and_then(Value::as_str) {
            let index = events.partition_point(|e| e.seq < verdict.seq);
            discard_selected(c, id, node, &events[..index])?;
            if !events
                .iter()
                .any(|e| e.kind == "card_started" && e.card_id == node && e.seq > verdict.seq)
            {
                crate::kept_copy::remove_tree(&step_dir(c, id, node).join("base"))?;
            }
        }
    }
    Ok(())
}

/// A finished or aborted run has no pending picks to retain.
pub(crate) fn discard_run(c: &Coordinator, id: &str, keep_sessions: bool) -> io::Result<()> {
    if run_dir(c, id).exists() {
        let events = c.ledger(id)?.read().map_err(crate::error::to_io)?;
        if let Some(verdict) = pending(&events) {
            let (copy, source) = selection(&events, verdict)?;
            let _workspace = c.inner.folder_workspace.lock().unwrap();
            let dir = attempt_dir(c, id, &copy.card_id, copy.attempt);
            crate::folder_snapshot::abandon(
                &source,
                &dir.join("base"),
                &dir.join("work"),
                &excluded(c, id, &source)?,
            )?;
        }
        // An unreviewed publication may have stopped after moving files.
        // Roll it back before dropping its journal, using its own operation plan.
        for copy in events.iter().filter(|event| {
            event.kind == COPY
                && event
                    .data
                    .get("gates")
                    .and_then(Value::as_array)
                    .is_some_and(Vec::is_empty)
        }) {
            let Some(source) = copy.data.get("source").and_then(Value::as_str) else {
                return Err(io::Error::other("the attempt's run folder is missing"));
            };
            let source = Path::new(source);
            let dir = attempt_dir(c, id, &copy.card_id, copy.attempt);
            crate::folder_snapshot::abandon_changes(
                source,
                &dir.join("base"),
                &dir.join("work"),
                &excluded(c, id, source)?,
            )?;
        }
        if keep_sessions {
            for step in fs::read_dir(run_dir(c, id))? {
                let step = step?.path();
                if !step.join("work").exists() {
                    // Older runs placed the live session inside an attempt.
                    continue;
                }
                let checkpoint = step.join("checkpoint");
                let incoming = step.join(".incoming");
                if checkpoint.exists() && incoming.exists() {
                    crate::folder_snapshot::abandon_changes(
                        &step.join("work"),
                        &checkpoint,
                        &incoming,
                        &[],
                    )?;
                }
                for entry in fs::read_dir(step)? {
                    let entry = entry?;
                    // The live session's folder, and what it is a copy of.
                    if entry.file_name() != "work"
                        && entry.file_name() != ahjo_node_kit::copied::MARK
                    {
                        crate::kept_copy::remove_tree(&entry.path())?;
                    }
                }
            }
        } else {
            crate::kept_copy::remove_tree(&run_dir(c, id))?;
        }
    }
    Ok(())
}

pub(crate) fn reviewed_path(
    c: &Coordinator,
    id: &str,
    events: &[RunEvent],
    origin: Option<&PublicOrigin>,
) -> Option<PathBuf> {
    let origin = origin?;
    let last = last_selection(events, &origin.card_id);
    let boundary = events.partition_point(|e| e.seq <= last);
    attempt_path(c, id, &events[boundary..], &origin.card_id, origin.attempt)
}
