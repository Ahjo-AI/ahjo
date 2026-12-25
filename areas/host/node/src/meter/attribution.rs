//! Who a group belongs to: the files of the tool that gave it room for what
//! was reserved (Host's ledger, or heavy's and gpu-lock's own while they
//! still admit work), and the group's process for its program, folder, user
//! and session.
//!
//! Only named fields are read. heavy's reservation carries a `note` (by
//! default the command line) and gpu-lock's claim a `purpose`; neither is
//! copied. From the process's environment only the keys in [`KEYS`] are
//! kept, and from its folder only the project folder above it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ahjo_admission::CardNeed;
use ahjo_host_contract::record::{
    GpuClaim, GroupAttribution, HeavyReservation, Measured, RECORD_VERSION, SessionRef, UserRef,
};

use crate::admission::{Error, Grant, clock_ms, files};

/// Where attribution reads from; tests point these at fakes.
#[derive(Clone, Debug)]
pub struct Sources {
    /// heavy's `state` folder, where `reservation-<token>` names each job
    /// (`[host] heavy_state`); none, no job is told as heavy's.
    pub heavy_state: Option<PathBuf>,
    /// gpu-lock's claims file (`[host] gpu_claims`); none, no group holds
    /// a claim.
    pub gpu_claims: Option<PathBuf>,
    pub proc: PathBuf,
    pub passwd: PathBuf,
}

impl Sources {
    /// This machine's processes and users; heavy's and gpu-lock's files
    /// only where the config names them.
    pub fn of_this_machine() -> Sources {
        Sources {
            heavy_state: None,
            gpu_claims: None,
            proc: "/proc".into(),
            passwd: "/etc/passwd".into(),
        }
    }
}

/// The environment keys read: where the process's tmux pane is, and the
/// harness's own id for its conversation. Never `AHJO_TMUX`: that names a
/// program to run, and the meter runs only the node's own.
const KEYS: &[&str] = &[
    "TMUX",
    "TMUX_PANE",
    "FREEHAND_SESSION",
    "CLAUDE_CODE_SESSION_ID",
    "CODEX_THREAD_ID",
];

/// Whether a value taken from another program is a plain short token
/// (a session id, a lane's name) and not free text that could carry
/// anything.
fn token(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

/// The group at `dir` (`unit` its last part), attributed at `at`; its
/// project folder is told against the private workspaces of `private`.
/// Host's ledger is in `records`, the folder its claims go to.
pub async fn attribute(
    sources: &Sources,
    records: &Path,
    private: &super::hours::PrivateList,
    dir: &Path,
    unit: &str,
    group: &str,
    at: u64,
) -> GroupAttribution {
    let heavy = unit
        .strip_prefix("heavy-")
        .and_then(|rest| rest.strip_suffix(".scope"))
        .and_then(|token| reservation(sources.heavy_state.as_deref()?, token));
    let host = unit
        .strip_prefix("host-")
        .and_then(|rest| rest.strip_suffix(".scope"))
        .map(|claim| grant(records, claim, at));
    let procs = super::cgroup::processes(dir);
    let pid = match heavy.as_ref().map(|(_, pid)| *pid) {
        Some(pid) if procs.contains(&pid) => Some(pid),
        _ => procs.first().copied(),
    };
    let reserved = match &host {
        Some(host) => host.as_ref().ok().map(|(reserved, _)| reserved.clone()),
        None => heavy.map(|(reserved, _)| reserved),
    };
    let Some(pid) = pid else {
        return GroupAttribution {
            v: RECORD_VERSION,
            group: group.to_owned(),
            at,
            pid: Measured::not("no process in it"),
            program: Measured::not("no process in it"),
            user: Measured::not("no process in it"),
            project_folder: Measured::not("no process in it"),
            session: Measured::not("no process in it"),
            heavy: reserved,
            gpu: Measured::not("no process in it"),
        };
    };
    let process = sources.proc.join(pid.to_string());
    let environment = environment(&process);
    GroupAttribution {
        v: RECORD_VERSION,
        group: group.to_owned(),
        at,
        pid: Measured::Value(pid),
        program: program(&process).into(),
        user: user(&process, &sources.passwd).into(),
        project_folder: project_folder(&process, private).into(),
        session: match &environment {
            Ok(environment) => session(environment).await.into(),
            Err(why) => Measured::not(why.clone()),
        },
        heavy: reserved,
        gpu: match (host, &sources.gpu_claims) {
            (Some(host), _) => host.map(|(_, card)| card),
            (None, Some(claims)) => gpu_claim(claims, pid),
            (None, None) => Ok(None),
        }
        .into(),
    }
}

/// What Host's ledger in `folder` says the job of `claim` has at `at`, and
/// what of that is of the graphics card.
fn grant(
    folder: &Path,
    claim: &str,
    at: u64,
) -> Result<(HeavyReservation, Option<GpuClaim>), String> {
    let ledger = files::read(folder).map_err(|error| match error {
        Error::NoLedger(_) => "Host's ledger is not there".to_owned(),
        Error::Unreadable { why, .. } | Error::Broken { why, .. } => {
            format!("Host's ledger: {why}")
        }
        other => other.to_string(),
    })?;
    let mut granted = ledger.granted.into_iter();
    let Grant {
        granted_at, needs, ..
    } = granted
        .find(|grant| grant.claim == claim)
        .ok_or("Host's ledger has no such job")?;
    // The ledger's times are on a clock of their own.
    let since = at.saturating_sub(clock_ms().saturating_sub(granted_at));
    let card = needs.card.map(|card| GpuClaim {
        budget: match card {
            CardNeed::Whole => 0,
            CardNeed::Memory(memory) => memory,
        },
        lane: None,
        priority: None,
        admitted: Some(since),
    });
    let reserved = HeavyReservation {
        memory: needs.hold,
        windows_memory: needs.windows,
        since,
    };
    Ok((reserved, card))
}

/// heavy's reservation for the job `token`, and the job's process.
fn reservation(state: &Path, token: &str) -> Option<(HeavyReservation, u32)> {
    let text = std::fs::read_to_string(state.join(format!("reservation-{token}"))).ok()?;
    let record: serde_json::Value = serde_json::from_str(&text).ok()?;
    let mib = |key: &str| record[key].as_u64().map(|mib| mib << 20);
    Some((
        HeavyReservation {
            memory: mib("memory_mb")?,
            windows_memory: mib("windows_mb").unwrap_or(0),
            since: (record["since_epoch"].as_f64()? * 1000.) as u64,
        },
        u32::try_from(record["pid"].as_u64()?).ok()?,
    ))
}

/// gpu-lock's live claim for `pid`: the payload's process is its group
/// leader (`group`), or the claim's own `pid`. gpu-lock keeps its claims
/// as an object, each under its own key; a file in any other shape is
/// said, never read as "no claim". A machine without the file has no
/// gpu-lock.
fn gpu_claim(claims: &Path, pid: u32) -> Result<Option<GpuClaim>, String> {
    let text = match std::fs::read_to_string(claims) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("gpu-lock's claims: {error}")),
    };
    let record: serde_json::Value =
        serde_json::from_str(&text).map_err(|error| format!("gpu-lock's claims: {error}"))?;
    let live = record["claims"]
        .as_object()
        .ok_or("gpu-lock's claims are not an object")?;
    let pid = u64::from(pid);
    let Some(claim) = live
        .values()
        .find(|claim| claim["group"].as_u64() == Some(pid) || claim["pid"].as_u64() == Some(pid))
    else {
        return Ok(None);
    };
    Ok(Some(GpuClaim {
        budget: claim["budget"]
            .as_u64()
            .ok_or("gpu-lock's claim has no budget")?
            << 20,
        lane: claim["lane"]
            .as_str()
            .filter(|lane| token(lane))
            .map(str::to_owned),
        priority: claim["priority"].as_i64(),
        admitted: claim["admitted"].as_f64().map(|s| (s * 1000.) as u64),
    }))
}

fn program(process: &Path) -> Result<String, String> {
    match std::fs::read_link(process.join("exe")) {
        Ok(exe) => exe
            .file_name()
            .map(|name| {
                name.to_string_lossy()
                    .trim_end_matches(" (deleted)")
                    .to_owned()
            })
            .ok_or_else(|| "its executable has no name".into()),
        // Another user's process: its name is still readable.
        Err(_) => std::fs::read_to_string(process.join("comm"))
            .map(|comm| comm.trim().to_owned())
            .map_err(|error| format!("its executable: {error}")),
    }
}

fn user(process: &Path, passwd: &Path) -> Result<UserRef, String> {
    let status = std::fs::read_to_string(process.join("status"))
        .map_err(|error| format!("its status: {error}"))?;
    let uid: u32 = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .and_then(|ids| ids.split_whitespace().next()?.parse().ok())
        .ok_or("no Uid in its status")?;
    let name = std::fs::read_to_string(passwd).ok().and_then(|passwd| {
        passwd.lines().find_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            (fields.nth(1)?.parse::<u32>().ok()? == uid).then(|| name.to_owned())
        })
    });
    Ok(UserRef { uid, name })
}

/// The nearest folder at or above the process's working folder that holds
/// a Beads store (`.beads/metadata.json`; a bare `.beads` folder is no
/// store): the project it works in. In a private workspace it is the
/// workspace's root, and nothing under the root is looked at; while the
/// private workspaces are not known it is the working folder itself,
/// looked at no further, so a reader that knows them later can tell.
fn project_folder(process: &Path, private: &super::hours::PrivateList) -> Result<String, String> {
    let cwd = std::fs::read_link(process.join("cwd"))
        .map_err(|error| format!("its working folder: {error}"))?;
    let roots =
        crate::host::processes::private::roots(private.list.as_deref(), private.home.as_deref());
    let Ok(roots) = roots.map(crate::host::processes::private::with_real) else {
        return Ok(cwd.to_string_lossy().into_owned());
    };
    if let Some(root) = roots
        .iter()
        .filter(|r| cwd.starts_with(r))
        .max_by_key(|r| r.as_os_str().len())
    {
        return Ok(root.to_string_lossy().into_owned());
    }
    cwd.ancestors()
        .find(|folder| folder.join(".beads/metadata.json").is_file())
        .map(|folder| folder.to_string_lossy().into_owned())
        .ok_or_else(|| "its working folder is in no project".into())
}

/// The process's environment, [`KEYS`] only.
fn environment(process: &Path) -> Result<HashMap<String, String>, String> {
    let raw = std::fs::read(process.join("environ"))
        .map_err(|error| format!("its environment: {error}"))?;
    Ok(raw
        .split(|byte| *byte == 0)
        .filter_map(|entry| {
            let entry = std::str::from_utf8(entry).ok()?;
            let (key, value) = entry.split_once('=')?;
            KEYS.contains(&key)
                .then(|| (key.to_owned(), value.to_owned()))
        })
        .collect())
}

/// The agent session the environment's tmux pane belongs to, as Ahjo's
/// own commands tell their sender.
async fn session(environment: &HashMap<String, String>) -> Result<SessionRef, String> {
    if !environment.contains_key("TMUX_PANE") {
        return Err("it runs outside tmux".into());
    }
    // Not the harness's id: given it, the lookup would read the
    // transcript for a model this record does not keep.
    let var = |name: &str| match name {
        "CLAUDE_CODE_SESSION_ID" => None,
        "AHJO_TMUX" => std::env::var(name).ok(),
        _ => environment.get(name).cloned(),
    };
    let session = ahjo_node_kit::from::Session::of(&var)
        .await
        .ok_or("its pane runs no agent harness")?;
    let key = ["CLAUDE_CODE_SESSION_ID", "CODEX_THREAD_ID"]
        .iter()
        .find_map(|name| environment.get(*name))
        .or(environment.get("FREEHAND_SESSION"))
        .map(|key| {
            Path::new(key)
                .file_name()
                .map_or_else(|| key.clone(), |name| name.to_string_lossy().into_owned())
        })
        .filter(|key| token(key));
    Ok(SessionRef {
        name: session.name,
        tmux_id: session.id,
        harness: session.harness,
        key,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_heavy_job_is_attributed_from_its_reservation_and_process_without_its_note() {
        let root = ahjo_testkit::fresh_dir("meter-attribution");
        let state = root.join("state");
        let proc = root.join("proc");
        let process = proc.join("4242");
        let project = root.join("srv/korpi");
        let group = root.join("heavyjobs.slice/heavy-abc.scope");
        for dir in [
            &state,
            &process,
            &project.join(".beads"),
            &project.join("src"),
            &group,
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(group.join("cgroup.procs"), "4242\n4250\n").unwrap();
        std::fs::write(
            state.join("reservation-abc"),
            r#"{"pid": 4242, "note": "cargo build --token sk-secret", "user": "perttu",
                "since": "2026-12-11 21:42:16", "since_epoch": 1797018136.9, "memory_mb": 2048,
                "windows_mb": 0, "cgroup": "/x", "path": "/y"}"#,
        )
        .unwrap();
        let claims = root.join("claims.json");
        std::fs::write(
            &claims,
            r#"{"capacity": 14365, "version": 3, "queue": {}, "history": [], "claims": {
                "0c1f": {"pid": 7, "group": 8, "budget": 0, "lane": "other"},
                "9e2d": {"pid": 4240, "group": 4242, "budget": 8192, "lane": "uid-1000",
                "priority": 0, "admitted": 1797018136.5, "purpose": "private prompt"}}}"#,
        )
        .unwrap();
        std::os::unix::fs::symlink("/usr/bin/cargo", process.join("exe")).unwrap();
        std::fs::write(project.join(".beads/metadata.json"), "{}").unwrap();
        // A stray `.beads` folder nearer the process is no store.
        std::fs::create_dir_all(project.join("src/.beads")).unwrap();
        std::os::unix::fs::symlink(project.join("src"), process.join("cwd")).unwrap();
        std::fs::write(
            process.join("status"),
            "Name:\tcargo\nUid:\t1000\t1000\t1000\t1000\n",
        )
        .unwrap();
        std::fs::write(
            process.join("environ"),
            "SECRET_TOKEN=sk-secret\0HOME=/home/x\0CLAUDE_CODE_SESSION_ID=abc-1\0",
        )
        .unwrap();
        let passwd = root.join("passwd");
        std::fs::write(
            &passwd,
            "root:x:0:0::/root:/bin/sh\nperttu:x:1000:1000::/home/perttu:/bin/bash\n",
        )
        .unwrap();
        let sources = Sources {
            heavy_state: Some(state),
            gpu_claims: Some(claims.clone()),
            proc,
            passwd,
        };
        // A private workspace elsewhere.
        let hideaway = root.join("hideaway");
        std::fs::create_dir_all(&hideaway).unwrap();
        let list = root.join("private-workspaces.json");
        std::fs::write(
            &list,
            serde_json::json!({"roots": [{"path": hideaway}]}).to_string(),
        )
        .unwrap();
        let private = super::super::hours::PrivateList {
            list: Some(list.clone()),
            home: None,
        };

        let attribution = attribute(
            &sources,
            &root,
            &private,
            &group,
            "heavy-abc.scope",
            "b:1",
            9,
        )
        .await;
        assert_eq!(attribution.pid, Measured::Value(4242));
        assert_eq!(attribution.program, Measured::Value("cargo".into()));
        assert_eq!(
            attribution.user,
            Measured::Value(UserRef {
                uid: 1000,
                name: Some("perttu".into())
            })
        );
        assert_eq!(
            attribution.project_folder,
            Measured::Value(project.to_string_lossy().into_owned())
        );
        assert_eq!(attribution.session, Measured::not("it runs outside tmux"));
        assert_eq!(
            attribution.heavy,
            Some(HeavyReservation {
                memory: 2 << 30,
                windows_memory: 0,
                since: 1_797_018_136_900
            })
        );
        let gpu = attribution.gpu.value().cloned().flatten().unwrap();
        assert_eq!(
            (gpu.budget, gpu.lane.as_deref()),
            (8 << 30, Some("uid-1000"))
        );
        let written = serde_json::to_string(&attribution).unwrap();
        for private in ["sk-secret", "cargo build", "private prompt", "/home/x"] {
            assert!(
                !written.contains(private),
                "{private} is not recorded: {written}"
            );
        }

        // A process in a pane that names its own tmux program: the meter
        // runs only the node's, so the program never runs.
        let ran = root.join("ran");
        let program = root.join("not-tmux");
        std::fs::write(&program, format!("#!/bin/sh\ntouch {}\n", ran.display())).unwrap();
        std::fs::set_permissions(
            &program,
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        std::fs::write(
            process.join("environ"),
            format!(
                "TMUX={}/no-socket,1,0\0TMUX_PANE=%1\0AHJO_TMUX={}\0",
                root.display(),
                program.display()
            ),
        )
        .unwrap();
        // A lane in words is free text, not a lane's name.
        std::fs::write(
            &claims,
            r#"{"claims": {"a": {"pid": 4242, "budget": 8192, "lane": "fix the login for anna"}}}"#,
        )
        .unwrap();
        let attribution = attribute(
            &sources,
            &root,
            &private,
            &group,
            "heavy-abc.scope",
            "b:1",
            10,
        )
        .await;
        assert!(!ran.exists(), "the process's own AHJO_TMUX was run");
        assert!(matches!(attribution.session, Measured::NotMeasured { .. }));
        assert_eq!(
            attribution.gpu.value().cloned().flatten().unwrap().lane,
            None
        );
        // A job in a private workspace has the workspace as its folder,
        // whatever store lies under it, which is never looked for; while
        // the workspaces are not known, its working folder.
        let inner = hideaway.join("deep/src");
        std::fs::create_dir_all(hideaway.join("deep/.beads")).unwrap();
        std::fs::write(hideaway.join("deep/.beads/metadata.json"), "{}").unwrap();
        std::fs::remove_file(process.join("cwd")).unwrap();
        std::os::unix::fs::symlink(&inner, process.join("cwd")).unwrap();
        assert_eq!(
            project_folder(&process, &private),
            Ok(hideaway.to_string_lossy().into_owned())
        );
        std::fs::remove_file(&list).unwrap();
        assert_eq!(
            project_folder(&process, &private),
            Ok(inner.to_string_lossy().into_owned())
        );
        // A file the meter cannot read is said; no file means no gpu-lock.
        std::fs::write(&claims, r#"{"claims": []}"#).unwrap();
        assert!(gpu_claim(&claims, 4242).is_err());
        std::fs::remove_file(&claims).unwrap();
        assert_eq!(gpu_claim(&claims, 4242), Ok(None));
        // With neither named, no job is heavy's and no group holds a claim.
        let unnamed = Sources {
            heavy_state: None,
            gpu_claims: None,
            ..sources.clone()
        };
        let attribution = attribute(
            &unnamed,
            &root,
            &private,
            &group,
            "heavy-abc.scope",
            "b:1",
            11,
        )
        .await;
        assert_eq!(attribution.heavy, None);
        assert_eq!(attribution.gpu, Measured::Value(None));
        // A job of Host's is told from Host's ledger alone, and one that is
        // not there is never told to be off the card.
        let attribution = attribute(
            &sources,
            &root,
            &private,
            &group,
            "host-abc.scope",
            "b:1",
            12,
        );
        let attribution = attribution.await;
        assert_eq!(attribution.pid, Measured::Value(4242));
        assert_eq!(attribution.heavy, None);
        assert_eq!(attribution.gpu, Measured::not("Host's ledger is not there"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
