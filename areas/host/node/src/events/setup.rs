//! Units the host's setup added, removed or renamed, from the history of
//! its `boot.toml`: each commit's file before and after, in one `git log`.
//! A unit is added when a section names it that did not, removed when it
//! no longer does, and renamed when one commit removes a unit and adds
//! another of the same file in the same section.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use ahjo_host_contract::{
    Process, ProcessManager,
    events::{EventSourceRead, MachineEvent, MachineEventKind, MachineEventSource},
    process_id,
};

use super::{Read, Window, row_of, whose};
use crate::host::processes::{
    name_of, private,
    setup::{self, Entry},
};
use crate::host::units;
use crate::meter::hours::PrivateList;

/// The most a `git log` of the setup may take.
const GIT: Duration = Duration::from_secs(15);

/// One manager's units in the boot record, by name.
type Units = BTreeMap<String, Entry>;

/// One change to the boot record in one commit.
#[derive(Clone, Debug, PartialEq)]
struct Change {
    commit: String,
    at: u64,
    manager: ProcessManager,
    kind: MachineEventKind,
    unit: String,
    /// The unit's name before, when it was renamed.
    was: Option<String>,
    entry: Entry,
    /// The units changed with it under the same name: a timer's service.
    with: Vec<String>,
}

/// What the setup's history gave, before the units are matched to the
/// process list.
pub(super) struct History {
    setup: Option<PathBuf>,
    changes: Result<Vec<Change>, String>,
    /// When `boot.toml` began, when that could be read.
    began: Option<u64>,
    /// Commits whose file did not read.
    unread: Vec<String>,
    window: Window,
    /// The private roots, or why they are not known.
    roots: Result<Vec<PathBuf>, String>,
    home: Option<PathBuf>,
}

/// Reads `boot.toml`'s commits in `window` from the setup folder.
pub(super) async fn read(setup: Option<&Path>, list: &PrivateList, window: Window) -> History {
    let roots = private::roots(&list.list, list.home.as_deref());
    let mut history = History {
        setup: setup.map(Path::to_owned),
        changes: Ok(vec![]),
        began: None,
        unread: vec![],
        window,
        roots,
        home: list.home.clone(),
    };
    let Some(setup) = setup else {
        history.changes = Err("this node names no host setup ([host] setup)".into());
        return history;
    };
    let since = format!("--since=@{}", window.from / 1000);
    let until = format!("--until=@{}", window.until.div_ceil(1000));
    let log = [
        "log",
        "--first-parent",
        "--diff-merges=first-parent",
        "--no-color",
        "--no-ext-diff",
        "--no-renames",
        "--unified=100000",
        "--format=%x1e%H %ct",
        since.as_str(),
        until.as_str(),
        "--",
        "boot.toml",
    ];
    let began = ["log", "--diff-filter=A", "--format=%ct", "--", "boot.toml"];
    let (log, began) = tokio::join!(git(setup, &log), git(setup, &began));
    history.began = began.ok().and_then(|out| {
        out.lines()
            .filter_map(|l| l.trim().parse::<u64>().ok())
            .min()
            .map(|s| s * 1000)
    });
    history.changes = log.map(|out| {
        let (changes, unread) = changes(&out);
        history.unread = unread;
        changes
    });
    history
}

async fn git(setup: &Path, args: &[&str]) -> Result<String, String> {
    let mut c = tokio::process::Command::new("git");
    c.arg("-C")
        .arg(setup)
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true);
    Ok(units::read(c, "git", GIT).await?.0)
}

/// The changes `git log`'s output shows, oldest first, and the commits
/// whose file did not read.
fn changes(out: &str) -> (Vec<Change>, Vec<String>) {
    let is_user = |section: &str| units::uid_of(section).is_some();
    let me = units::own_user();
    let mut found = Vec::new();
    let mut unread = Vec::new();
    for chunk in out.split('\u{1e}').filter(|c| !c.trim().is_empty()) {
        let mut lines = chunk.lines();
        let Some((commit, at)) = lines.next().and_then(|head| head.split_once(' ')) else {
            continue;
        };
        let Ok(at) = at.trim().parse::<u64>() else {
            continue;
        };
        let (before, after) = sides(lines);
        let (Ok(before), Ok(after)) = (
            setup::parse(&before, is_user),
            setup::parse(&after, is_user),
        ) else {
            unread.push(commit.chars().take(7).collect());
            continue;
        };
        let mut managers: Vec<(ProcessManager, &Units, &Units)> =
            vec![(ProcessManager::System, &before.system, &after.system)];
        let empty = BTreeMap::new();
        let users: BTreeSet<&String> = before.users.keys().chain(after.users.keys()).collect();
        for user in users {
            let manager = match me.as_deref() == Some(user.as_str()) {
                true => ProcessManager::User,
                false => ProcessManager::OtherUser(user.clone()),
            };
            managers.push((
                manager,
                before.users.get(user).unwrap_or(&empty),
                after.users.get(user).unwrap_or(&empty),
            ));
        }
        for (manager, before, after) in managers {
            let mut added: Vec<&String> =
                after.keys().filter(|u| !before.contains_key(*u)).collect();
            let removed: Vec<&String> = before.keys().filter(|u| !after.contains_key(*u)).collect();
            let change = |kind, unit: &str, was: Option<&str>, entry: &Entry| Change {
                commit: commit.to_owned(),
                at: at * 1000,
                manager: manager.clone(),
                kind,
                unit: unit.to_owned(),
                was: was.map(str::to_owned),
                entry: entry.clone(),
                with: vec![],
            };
            for gone in removed {
                let entry = &before[gone];
                let renamed = added
                    .iter()
                    .position(|new| entry.source.is_some() && after[*new].source == entry.source);
                match renamed {
                    Some(i) => {
                        let new = added.remove(i);
                        found.push(change(
                            MachineEventKind::Changed,
                            new,
                            Some(gone),
                            &after[new],
                        ));
                    }
                    None => found.push(change(MachineEventKind::Removed, gone, None, entry)),
                }
            }
            for new in added {
                found.push(change(MachineEventKind::Added, new, None, &after[new]));
            }
        }
    }
    let mut found = together(found);
    found.sort_by_key(|c| c.at);
    (found, unread)
}

/// One commit's changes of the same kind to units of one name (a timer
/// and its service) as one, under the unit that is not the service: the
/// process list shows them as one row, by that unit.
fn together(changes: Vec<Change>) -> Vec<Change> {
    let stem = |unit: &str| unit.rsplit_once('.').map_or(unit, |(s, _)| s).to_owned();
    let mut out: Vec<Change> = Vec::new();
    for c in changes {
        let same = out.iter_mut().find(|o| {
            o.commit == c.commit
                && o.manager == c.manager
                && o.kind == c.kind
                && stem(&o.unit) == stem(&c.unit)
                && o.was.as_deref().map(stem) == c.was.as_deref().map(stem)
        });
        match same {
            None => out.push(c),
            Some(o) if o.unit.ends_with(".service") && !c.unit.ends_with(".service") => {
                let service = std::mem::replace(o, c);
                o.with.push(service.unit);
                o.with.extend(service.with);
            }
            Some(o) => o.with.push(c.unit),
        }
    }
    out
}

/// A whole-file diff's two sides: the file before the commit and after
/// it. A file the commit made has nothing before.
fn sides<'a>(lines: impl Iterator<Item = &'a str>) -> (String, String) {
    let (mut before, mut after) = (String::new(), String::new());
    let mut in_hunk = false;
    for line in lines {
        if line.starts_with("@@") {
            in_hunk = true;
            continue;
        }
        if !in_hunk {
            continue;
        }
        let (mark, text) = line.split_at(line.len().min(1));
        let side = match mark {
            " " => [&mut before, &mut after].into_iter().collect::<Vec<_>>(),
            "-" => vec![&mut before],
            "+" => vec![&mut after],
            _ => vec![],
        };
        for side in side {
            side.push_str(text);
            side.push('\n');
        }
    }
    (before, after)
}

impl History {
    /// The events, each unit named by its process list's row where it
    /// has one.
    pub(super) fn into_events(self, rows: &[Process]) -> Read {
        let changes = match self.changes {
            Ok(changes) => changes,
            Err(e) => return Read::not_read(MachineEventSource::SetupHistory, e),
        };
        let setup = self.setup.as_deref();
        let folder = setup.and_then(Path::file_name).map_or_else(
            || "the host's setup".to_owned(),
            |f| f.to_string_lossy().into_owned(),
        );
        let events = changes
            .iter()
            .map(|c| {
                let source = c.entry.source.as_deref();
                let path = source.map(|s| match setup {
                    Some(setup) => setup::source_path(setup, s),
                    None => PathBuf::from(s),
                });
                let is_private = match &self.roots {
                    Err(_) => true,
                    Ok(roots) => [Some(c.unit.as_str()), c.was.as_deref()]
                        .into_iter()
                        .flatten()
                        .any(|name| {
                            let said = path
                                .as_ref()
                                .map(|p| format!("FragmentPath={}", p.display()))
                                .unwrap_or_default();
                            private::holds(roots, self.home.as_deref(), name, &said)
                        }),
                };
                let row = row_of(rows, &c.manager, &c.unit);
                let name = row.map_or_else(|| name_of(&c.unit), |r| r.name.clone());
                let short: String = c.commit.chars().take(7).collect();
                let whose = whose(&c.manager);
                let with: String = c.with.iter().map(|u| format!(" and {u}")).collect();
                let (text, done) = match (&c.kind, c.was.as_deref()) {
                    (MachineEventKind::Changed, Some(was)) => (
                        format!("{} renamed {name}", name_of(was)),
                        format!("renamed {was} to {}{with}", c.unit),
                    ),
                    (MachineEventKind::Removed, _) => (
                        format!("{name} removed from the host's setup"),
                        format!("removed {}{with}", c.unit),
                    ),
                    _ => (
                        format!("{name} added to the host's setup"),
                        format!("added {}{with}", c.unit),
                    ),
                };
                let how = match (c.entry.masked, c.entry.boot) {
                    (true, _) => "masked",
                    (_, true) => "started at boot",
                    _ => "started when asked",
                };
                let detail = match (is_private, &path) {
                    (true, _) => format!(
                        "Commit {short} of {folder}'s boot.toml {done} for {whose} systemd. \
                         It is a private workspace's unit (or that could not be told): \
                         its file is not named."
                    ),
                    (false, Some(path)) => format!(
                        "Commit {short} of {folder}'s boot.toml {done} for {whose} systemd, \
                         {how}, from {}.",
                        path.display()
                    ),
                    (false, None) => format!(
                        "Commit {short} of {folder}'s boot.toml {done} for {whose} systemd, {how}."
                    ),
                };
                let owner = match is_private {
                    true => row.and_then(|r| r.owner.clone()),
                    false => row
                        .and_then(|r| r.owner.clone())
                        .or_else(|| path.as_deref().and_then(setup::project_of)),
                };
                MachineEvent {
                    id: format!("setup:{}:{}", c.commit, process_id(&c.manager, &c.unit)),
                    source: MachineEventSource::SetupHistory,
                    at: c.at,
                    kind: c.kind,
                    unit: Some(c.unit.clone()),
                    process: row.map(|r| r.id.clone()),
                    owner,
                    text,
                    detail,
                    is_private,
                }
            })
            .collect();
        let not_read = (!self.unread.is_empty()).then(|| {
            format!(
                "boot.toml did not read at commit {}",
                self.unread.join(", ")
            )
        });
        Read {
            events,
            source: EventSourceRead {
                source: MachineEventSource::SetupHistory,
                holds_from: self.window.short(self.began),
                not_read,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_whole_file_diff_gives_the_file_before_and_after() {
        let diff = "\ndiff --git a/boot.toml b/boot.toml\n--- a/boot.toml\n+++ b/boot.toml\n\
                    @@ -1,3 +1,3 @@\n [system]\n-\"a.service\" = { boot = true }\n\
                    +\"b.service\" = { boot = true }\n \"c.service\" = { boot = false }\n";
        let (before, after) = sides(diff.lines());
        assert_eq!(
            before,
            "[system]\n\"a.service\" = { boot = true }\n\"c.service\" = { boot = false }\n"
        );
        assert_eq!(
            after,
            "[system]\n\"b.service\" = { boot = true }\n\"c.service\" = { boot = false }\n"
        );
    }

    #[test]
    fn a_timer_and_its_service_removed_together_are_one_change() {
        let out = "\u{1e}c2 200\n\n@@ -1 +1 @@\n [system]\n\
                   -\"nightly.service\" = { source = \"units/nightly.service\" }\n\
                   -\"nightly.timer\" = { source = \"units/nightly.timer\" }\n\
                   -\"other.service\" = { source = \"units/other.service\" }\n";
        let (changes, _) = changes(out);
        let seen: Vec<_> = changes
            .iter()
            .map(|c| (c.unit.as_str(), c.with.clone()))
            .collect();
        assert_eq!(
            seen,
            [
                ("nightly.timer", vec!["nightly.service".to_owned()]),
                ("other.service", vec![]),
            ]
        );
    }

    #[test]
    fn a_unit_of_the_same_file_under_a_new_name_is_renamed() {
        let out = "\u{1e}c2 200\n\n@@ -1 +1 @@\n [system]\n\
                   -\"desk@old.service\" = { source = \"/srv/desk/desk@.service\", boot = true }\n\
                   +\"desk@new.service\" = { source = \"/srv/desk/desk@.service\", boot = true }\n\
                   -\"gone.service\" = { source = \"units/gone.service\" }\n\
                   +\"fresh.service\" = { source = \"units/fresh.service\" }\n\
                   \u{1e}c1 100\n\n@@ -0,0 +1 @@\n+[system]\n\
                   +\"desk@old.service\" = { source = \"/srv/desk/desk@.service\", boot = true }\n\
                   +\"gone.service\" = { source = \"units/gone.service\" }\n";
        let (changes, unread) = changes(out);
        assert!(unread.is_empty());
        let seen: Vec<_> = changes
            .iter()
            .map(|c| (c.commit.as_str(), c.kind, c.unit.as_str(), c.was.as_deref()))
            .collect();
        assert_eq!(
            seen,
            [
                ("c1", MachineEventKind::Added, "desk@old.service", None),
                ("c1", MachineEventKind::Added, "gone.service", None),
                (
                    "c2",
                    MachineEventKind::Changed,
                    "desk@new.service",
                    Some("desk@old.service")
                ),
                ("c2", MachineEventKind::Removed, "gone.service", None),
                ("c2", MachineEventKind::Added, "fresh.service", None),
            ]
        );
    }
}
