//! Private workspaces' units: they show by name, state and description,
//! but their logs are never read for anyone. The roots are those of the
//! list Context Citadel's transcript readers share, which the terminals
//! area also reads to keep private sessions' screens out of reports:
//!
//! ```json
//! {"roots": [{"path": "~/tavern"}, {"path": "/retreat"}]}
//! ```
//!
//! A unit is private when its name holds a root's folder name as one of
//! its words (`desk@retreat`, `tavern-backup`), or when what systemd says
//! of it (its unit file, working folder, command) names a path at or
//! below a root. A missing list names no private workspace; a list that
//! does not read makes every unit private, so a broken list hides logs
//! rather than shows them.

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// The shared list, where Context Citadel keeps it.
pub const SHARED_LIST: &str = "/srv/context-citadel/lib/private-workspaces.json";

#[derive(Deserialize)]
struct List {
    roots: Vec<Root>,
}

#[derive(Deserialize)]
struct Root {
    path: String,
}

/// The private roots `list` names, a leading `~/` under `home`. None when
/// the list is missing; an error when it does not read.
pub fn roots(list: &Path, home: Option<&Path>) -> Result<Vec<PathBuf>, String> {
    let text = match std::fs::read_to_string(list) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(format!("{}: {e}", list.display())),
    };
    let list: List = serde_json::from_str(&text).map_err(|e| format!("{}: {e}", list.display()))?;
    list.roots
        .into_iter()
        .map(|r| match r.path.strip_prefix("~/") {
            Some(rest) => home
                .map(|h| h.join(rest))
                .ok_or_else(|| format!("{} names ~ and no home is known", r.path)),
            None => Ok(PathBuf::from(r.path)),
        })
        .collect()
}

/// Whether the unit `name`, of which systemd said `said`, belongs to a
/// private workspace under `roots`.
pub fn holds(roots: &[PathBuf], name: &str, said: &str) -> bool {
    let words: Vec<&str> = name
        .split(['@', '-', '_', '.'])
        .filter(|w| !w.is_empty())
        .collect();
    roots.iter().any(|root| {
        let folder = root.file_name().and_then(|f| f.to_str());
        folder.is_some_and(|f| words.contains(&f))
            || said
                .split(|c: char| c.is_whitespace() || matches!(c, '=' | ';' | '"' | '\''))
                .any(|w| Path::new(w).starts_with(root))
    })
}

/// What a path unit watches, each path at or below a private root (any
/// path, when the roots are not known) said only as a private
/// workspace's: `PathChanged=/home/u/tavern/x` becomes
/// `PathChanged=a private workspace's file`.
pub fn hide_paths(triggers: &mut [String], roots: Option<&[PathBuf]>) {
    for trigger in triggers {
        let Some((kind, path)) = trigger.split_once('=') else {
            continue;
        };
        let private = path.starts_with('/')
            && roots.is_none_or(|roots| roots.iter().any(|r| Path::new(path).starts_with(r)));
        if private {
            *trigger = format!("{kind}=a private workspace's file");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_root_is_found_by_name_or_by_path() {
        let roots = vec![PathBuf::from("/home/u/tavern"), PathBuf::from("/retreat")];
        assert!(holds(&roots, "desk@retreat.service", ""));
        assert!(holds(&roots, "tavern-backup.timer", ""));
        let said = "WorkingDirectory=/home/u/tavern/desk\nExecStart={ path=/usr/bin/x ; }";
        assert!(holds(&roots, "quiet.service", said));
        assert!(!holds(
            &roots,
            "desk@korpi.service",
            "WorkingDirectory=/srv/desk"
        ));
        // A neighbour of a root is not under it, nor a word that only
        // starts like one.
        assert!(!holds(
            &roots,
            "retreats.service",
            "WorkingDirectory=/home/u/taverns"
        ));
    }

    #[test]
    fn a_watched_path_in_a_private_workspace_is_not_named() {
        let roots = vec![PathBuf::from("/home/u/tavern")];
        let mut triggers = vec![
            "PathChanged=/home/u/tavern/desk/state.json".to_owned(),
            "PathChanged=/srv/data/desk/state.json".to_owned(),
            "OnCalendar=*-*-* 05:30:00".to_owned(),
        ];
        hide_paths(&mut triggers, Some(&roots));
        assert_eq!(
            triggers,
            [
                "PathChanged=a private workspace's file",
                "PathChanged=/srv/data/desk/state.json",
                "OnCalendar=*-*-* 05:30:00"
            ]
        );
        hide_paths(&mut triggers, None);
        assert_eq!(triggers[1], "PathChanged=a private workspace's file");
        assert_eq!(triggers[2], "OnCalendar=*-*-* 05:30:00");
    }

    #[test]
    fn a_missing_list_names_none_and_a_broken_one_is_an_error() {
        let dir = std::env::temp_dir().join(format!("ahjo-private-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let list = dir.join("private-workspaces.json");
        assert_eq!(roots(&list, None), Ok(vec![]));
        std::fs::write(
            &list,
            r#"{"roots": [{"path": "~/tavern"}, {"path": "/retreat"}]}"#,
        )
        .unwrap();
        assert_eq!(
            roots(&list, Some(Path::new("/home/u"))),
            Ok(vec![
                PathBuf::from("/home/u/tavern"),
                PathBuf::from("/retreat")
            ])
        );
        assert!(roots(&list, None).is_err(), "~ with no home");
        std::fs::write(&list, "{").unwrap();
        assert!(roots(&list, Some(Path::new("/home/u"))).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
