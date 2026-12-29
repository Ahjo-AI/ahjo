//! Who a group belongs to: Host's ledger for what was reserved, and the
//! group's process for its program, folder, user and session.
//!
//! Only named fields are read. From the process's environment only the keys in [`KEYS`] are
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
    pub proc: PathBuf,
    pub passwd: PathBuf,
}

impl Sources {
    /// This machine's processes and users.
    pub fn of_this_machine() -> Sources {
        Sources {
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

/// The group at `dir` (`unit` its last part), attributed at `at`.
/// Host's ledger is in `records`, the folder its claims go to.
pub async fn attribute(
    sources: &Sources,
    records: &Path,
    dir: &Path,
    unit: &str,
    group: &str,
    at: u64,
) -> GroupAttribution {
    let host = unit
        .strip_prefix("host-")
        .and_then(|rest| rest.strip_suffix(".scope"))
        .map(|claim| grant(records, claim));
    let pid = super::cgroup::processes(dir).first().copied();
    let reserved = match &host {
        Some(Ok((reserved, _))) => Some(reserved.clone()),
        _ => None,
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
        project_folder: folder(&process).into(),
        session: match &environment {
            Ok(environment) => session(environment).await.into(),
            Err(why) => Measured::not(why.clone()),
        },
        heavy: reserved,
        gpu: host
            .map_or(Ok(None), |host| host.map(|(_, card)| card))
            .into(),
    }
}

/// What Host's ledger in `folder` says the job of `claim` has, and what of
/// that is of the graphics card.
fn grant(folder: &Path, claim: &str) -> Result<(HeavyReservation, Option<GpuClaim>), String> {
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
    // The ledger's times are on a clock of their own: both are read now.
    let since = super::now_ms().saturating_sub(clock_ms().saturating_sub(granted_at));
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

/// The project the process works in ([`project_folder`]).
fn folder(process: &Path) -> Result<String, String> {
    let cwd = std::fs::read_link(process.join("cwd"))
        .map_err(|error| format!("its working folder: {error}"))?;
    project_folder(&cwd)
}

/// The project folder `cwd` is in: the nearest at or above it that holds a
/// Beads store.
pub(crate) fn project_folder(cwd: &Path) -> Result<String, String> {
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
    async fn a_group_is_told_by_its_process_without_its_secrets() {
        let root = ahjo_testkit::fresh_dir("meter-attribution");
        let proc = root.join("proc");
        let process = proc.join("4242");
        let project = root.join("srv/korpi");
        let group = root.join("hostjobs.slice/other.scope");
        for dir in [
            &process,
            &project.join(".beads"),
            &project.join("src"),
            &group,
        ] {
            std::fs::create_dir_all(dir).unwrap();
        }
        std::fs::write(group.join("cgroup.procs"), "4242\n4250\n").unwrap();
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
        let sources = Sources { proc, passwd };
        let attribution = attribute(&sources, &root, &group, "other.scope", "b:1", 9).await;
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
        assert_eq!(attribution.heavy, None);
        assert_eq!(attribution.gpu, Measured::Value(None));
        let written = serde_json::to_string(&attribution).unwrap();
        for private in ["sk-secret", "/home/x"] {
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
        let attribution = attribute(&sources, &root, &group, "other.scope", "b:1", 10).await;
        assert!(!ran.exists(), "the process's own AHJO_TMUX was run");
        assert!(matches!(attribution.session, Measured::NotMeasured { .. }));
        // A job of Host's is told from Host's ledger alone, and one that is
        // not there is never told to be off the card.
        let attribution = attribute(&sources, &root, &group, "host-abc.scope", "b:1", 12);
        let attribution = attribution.await;
        assert_eq!(attribution.pid, Measured::Value(4242));
        assert_eq!(attribution.heavy, None);
        assert_eq!(attribution.gpu, Measured::not("Host's ledger is not there"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
