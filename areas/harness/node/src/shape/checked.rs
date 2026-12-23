//! Which version of its program a reader's rules were checked with, and
//! whether that one is installed. A program that has changed since may do
//! otherwise: nothing is then shown as seen in a run.
//!
//! Claude Code's and Codex's readers say of nothing that it was seen in a run
//! ([`Basis`]), so they name no version.

use super::{agy, freehand, grok, pi};
use crate::{Home, tools};
use ahjo_harness_contract::shape::{Basis, Fact, Shape};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

/// How long a program may take to say its version while a page waits for it;
/// the four took up to 0.4 s.
const PATIENCE: Duration = Duration::from_secs(2);

/// How long an answer, or none, is good for while its file stays the same: a
/// script can start another program than it did.
const GOOD_FOR: Duration = Duration::from_secs(600);

fn checked_with(harness: &str) -> Option<&'static str> {
    Some(match harness {
        "agy" => agy::CHECKED,
        "freehand" => freehand::CHECKED,
        "grok" => grok::CHECKED,
        "pi" => pi::CHECKED,
        _ => return None,
    })
}

/// What a program's file was when it was asked for its version: one that is
/// updated is another file, or changed.
#[derive(Clone, PartialEq)]
struct Stamp {
    file: PathBuf,
    size: u64,
    modified: Option<SystemTime>,
    /// npm gives every file it installs the same time of change.
    #[cfg(unix)]
    changed: (u64, i64, i64),
}

fn stamp(program: &Path) -> Option<Stamp> {
    let file = program.canonicalize().ok()?;
    let meta = file.metadata().ok()?;
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    Some(Stamp {
        size: meta.len(),
        modified: meta.modified().ok(),
        #[cfg(unix)]
        changed: (meta.ino(), meta.ctime(), meta.ctime_nsec()),
        file,
    })
}

/// The installed program of a harness, as its reader needs to know it.
#[derive(Clone, Debug, PartialEq)]
pub enum Installed {
    /// None is found where this node looks for programs; the user's shell may
    /// find one.
    Missing,
    /// It did not say its version, or not soon enough.
    Silent,
    Version(String),
}

/// The versions the installed programs gave, each asked for again when its
/// file is another one or some time has passed.
#[derive(Default)]
pub struct Versions(Mutex<HashMap<&'static str, (Stamp, Instant, Installed)>>);

impl Versions {
    /// None for a harness whose reader names no version.
    pub async fn installed(&self, home: &Home, harness: &str) -> Option<Installed> {
        checked_with(harness)?;
        let tool = tools::TOOLS.iter().find(|t| t.id == harness)?;
        let Some((program, now)) = home
            .which(tool.command)
            .and_then(|p| stamp(&p).map(|now| (p, now)))
        else {
            return Some(Installed::Missing);
        };
        if let Some((then, asked, known)) = self.0.lock().unwrap().get(tool.id)
            && *then == now
            && asked.elapsed() < GOOD_FOR
        {
            return Some(known.clone());
        }
        let said = match tokio::time::timeout(PATIENCE, tools::version(home, &program)).await {
            Ok(Some(version)) => Installed::Version(version),
            Ok(None) | Err(_) => Installed::Silent,
        };
        let mut all = self.0.lock().unwrap();
        all.insert(tool.id, (now, Instant::now(), said.clone()));
        Some(said)
    }
}

/// Says in `shape` which version its rules were checked with and which one is
/// installed. Unless they are known to be the same, nothing is said to have
/// been seen in a run.
pub fn tell(shape: &mut Shape, installed: &Installed) {
    let Some(checked) = checked_with(&shape.harness) else {
        return;
    };
    let Some(tool) = tools::TOOLS.iter().find(|t| t.id == shape.harness) else {
        return;
    };
    let (value, unlike) = match installed {
        Installed::Version(v) if v == checked => (Some(v.clone()), None),
        Installed::Version(v) => (
            Some(v.clone()),
            Some(format!("{} {v} is installed", tool.name)),
        ),
        Installed::Silent => (
            None,
            Some(format!(
                "the installed {} did not say its version",
                tool.name
            )),
        ),
        Installed::Missing => (
            None,
            Some(format!(
                "{} is not found where this node looks for programs",
                tool.name
            )),
        ),
    };
    if let Some(unlike) = unlike {
        shape.notes.insert(0, format!(
            "{unlike}, and these rules were checked with version {checked}: the one you use may read other files, or treat them differently"
        ));
        let seen = (shape.instructions.iter_mut().map(|i| &mut i.basis))
            .chain(shape.skills.iter_mut().map(|s| &mut s.basis))
            .chain(shape.hooks.iter_mut().map(|h| &mut h.basis))
            .chain(shape.settings.iter_mut().map(|s| &mut s.basis))
            .chain(shape.servers.iter_mut().map(|s| &mut s.basis))
            .flatten()
            .chain(shape.facts.iter_mut().map(|f| &mut f.basis));
        for basis in seen.filter(|b| **b == Basis::Observed) {
            *basis = Basis::Inferred;
        }
    }
    shape.facts.push(Fact {
        about: "version".into(),
        basis: match value {
            Some(_) => Basis::Observed,
            None => Basis::Unknown,
        },
        value,
        from: format!("{} --version", tool.command),
        why: Some(format!("the rules here were checked with {checked}")),
        modes: vec![],
    });
}
