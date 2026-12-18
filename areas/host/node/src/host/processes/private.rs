//! Private workspaces' units: they show by name, state and description,
//! but their logs are never read for anyone. A description names no path
//! of theirs, and a transient one's, which is its command line, is not
//! said. The roots are those of the
//! list Context Citadel's transcript readers share, which the terminals
//! area also reads to keep private sessions' screens out of reports:
//!
//! ```json
//! {"roots": [{"path": "~/tavern"}, {"path": "/retreat"}]}
//! ```
//!
//! A unit is private when its name holds a root's folder name as one of
//! its words (`desk@retreat`, `tavern-backup`), or when what systemd says
//! of it (its unit file and drop-ins, folders, environment files or
//! commands) names a path at or below a root. A list that is missing or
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

/// The private roots `list` names, a leading `~/` under `home`; an error
/// when the list is missing or does not read, since then no unit can be
/// told not to be private.
pub fn roots(list: &Path, home: Option<&Path>) -> Result<Vec<PathBuf>, String> {
    let text = std::fs::read_to_string(list).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("{} is missing", list.display()),
        _ => format!("{}: {e}", list.display()),
    })?;
    // serde's words may quote what it read, a root among it: only where.
    let parsed: List = serde_json::from_str(&text).map_err(|e| {
        format!(
            "{} is no list of private workspaces (line {}, column {})",
            list.display(),
            e.line(),
            e.column()
        )
    })?;
    parsed
        .roots
        .into_iter()
        .map(|r| match r.path.strip_prefix("~/") {
            Some(rest) => home
                .map(|h| h.join(rest))
                .ok_or_else(|| format!("{} names ~ and no home is known", list.display())),
            None => Ok(PathBuf::from(r.path)),
        })
        .collect()
}

/// Whether the unit `name`, of which systemd said `said`, belongs to a
/// private workspace under `roots`. Each path in what systemd said counts:
/// split at lists (`a,b`, `a:b`), its prefixes taken off (`-/x`, `!/x`,
/// `+/x`, `@/x`), after a flag letter (`-v/x`), `~/` read under `home`.
/// A path not already under a root is also taken with its links resolved,
/// as far as it exists; one under a root is never looked at on disk.
pub fn holds(roots: &[PathBuf], home: Option<&Path>, name: &str, said: &str) -> bool {
    let words: Vec<&str> = name
        .split(['@', '-', '_', '.'])
        .filter(|w| !w.is_empty())
        .collect();
    let under = |p: &Path, reals: &[PathBuf]| roots.iter().chain(reals).any(|r| p.starts_with(r));
    if roots.iter().any(|root| {
        let folder = root.file_name().and_then(|f| f.to_str());
        folder.is_some_and(|f| words.contains(&f))
    }) {
        return true;
    }
    let paths: Vec<PathBuf> = said
        .split(|c: char| {
            c.is_whitespace() || matches!(c, '=' | ';' | '"' | '\'' | '(' | ')' | ',' | ':')
        })
        .filter_map(|w| path_in(w, home))
        .collect();
    if paths.iter().any(|p| under(p, &[])) {
        return true;
    }
    let reals: Vec<PathBuf> = roots
        .iter()
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .collect();
    paths
        .iter()
        .any(|p| under(p, &reals) || resolved(p).is_some_and(|r| under(&r, &reals)))
}

/// The path a word of a unit's settings names, if any: `/x`, `~/x` under
/// `home`, `-/x`, `!/x`, `+/x`, `@/x`, or a flag's `-v/x`.
fn path_in(word: &str, home: Option<&Path>) -> Option<PathBuf> {
    let flagged = word.starts_with('-');
    let mut w = word.trim_start_matches(['-', '!', '+', '@']);
    if flagged && !w.starts_with(['/', '~']) {
        let letters = w
            .find('/')
            .filter(|&i| i > 0 && w[..i].chars().all(|c| c.is_ascii_alphanumeric()))?;
        w = &w[letters..];
    }
    match w.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => {
            home.map(|h| h.join(rest.trim_start_matches('/')))
        }
        _ => w.starts_with('/').then(|| PathBuf::from(w)),
    }
}

/// `path` with its links resolved as far as it exists: its longest
/// existing parent resolved, and the rest joined on.
fn resolved(path: &Path) -> Option<PathBuf> {
    path.ancestors().find_map(|a| {
        let real = std::fs::canonicalize(a).ok()?;
        Some(real.join(path.strip_prefix(a).ok()?))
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

/// Where the list of private workspaces is (`[host] private_workspaces`),
/// and the home a `~/` in it is read under.
#[derive(Clone, Debug, Default)]
pub struct PrivateList {
    pub list: PathBuf,
    pub home: Option<PathBuf>,
}

impl PrivateList {
    /// The roots it names, with their real paths ([`with_real`]); none
    /// while it does not read.
    pub fn roots(&self) -> Option<Vec<PathBuf>> {
        roots(&self.list, self.home.as_deref()).ok().map(with_real)
    }
}

/// `roots` and, for each that is a link, its real path: a folder read
/// from the machine is a real path. Only the roots themselves are looked
/// at, never anything under one.
pub fn with_real(roots: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut both = Vec::with_capacity(roots.len() * 2);
    for root in roots {
        if let Ok(real) = std::fs::canonicalize(&root)
            && real != root
        {
            both.push(real);
        }
        both.push(root);
    }
    both
}

/// Whether `path` is at or below one of `roots`, compared component by
/// component; every path is, while the roots are not known.
pub fn under(roots: Option<&[PathBuf]>, path: &Path) -> bool {
    roots.is_none_or(|roots| roots.iter().any(|r| path.starts_with(r)))
}

/// `text`, a unit's description, with each word that names a path at or
/// below a private root (any path, when `roots` is none) said only as a
/// private workspace's: `Sweep /home/u/tavern/drop` becomes `Sweep a
/// private workspace's file`.
pub fn hide_paths_in(text: &str, roots: Option<&[PathBuf]>, home: Option<&Path>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        let space = rest.len() - rest.trim_start().len();
        out.push_str(&rest[..space]);
        rest = &rest[space..];
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let word = &rest[..end];
        let private = paths_in(word, home)
            .any(|p| roots.is_none_or(|roots| roots.iter().any(|r| p.starts_with(r))));
        out.push_str(match private {
            true => "a private workspace's file",
            false => word,
        });
        rest = &rest[end..];
    }
    out
}

/// Whether `text` names a path anywhere, as [`hide_paths_in`] reads it.
pub fn names_a_path(text: &str, home: Option<&Path>) -> bool {
    text.split_whitespace()
        .any(|w| paths_in(w, home).next().is_some())
}

/// The paths one word names, split at lists and settings as [`holds`]
/// splits them.
fn paths_in<'a>(word: &'a str, home: Option<&'a Path>) -> impl Iterator<Item = PathBuf> + 'a {
    word.split(['=', ';', '"', '\'', '(', ')', ',', ':'])
        .filter_map(move |w| path_in(w, home))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_private_root_is_found_by_name_or_by_path() {
        let roots = vec![PathBuf::from("/home/u/tavern"), PathBuf::from("/retreat")];
        let home = Some(Path::new("/home/u"));
        let holds = |name: &str, said: &str| holds(&roots, home, name, said);
        assert!(holds("desk@retreat.service", ""));
        assert!(holds("tavern-backup.timer", ""));
        let said = "WorkingDirectory=/home/u/tavern/desk\nExecStart={ path=/usr/bin/x ; }";
        assert!(holds("quiet.service", said));
        // However systemd writes it: prefixed, under ~, in an environment
        // file, a command before the start, or a drop-in.
        for said in [
            "WorkingDirectory=-/home/u/tavern",
            "WorkingDirectory=~/tavern/desk",
            "EnvironmentFiles=/home/u/tavern/.env (ignore_errors=yes)",
            "ExecStartPre={ path=/bin/sh ; argv[]=/bin/sh -c !/retreat/x ; }",
            "DropInPaths=/home/u/.config/systemd/user/q.service.d/x.conf /retreat/q.conf",
        ] {
            assert!(holds("quiet.service", said), "{said}");
        }
        // In a list, after a flag, or among a search path.
        for said in [
            "ExecStart={ path=/usr/bin/docker ; argv[]=/usr/bin/docker run -v/retreat:/data ; }",
            "ExecStart={ argv[]=/bin/x --dirs=/a,/retreat/x ; }",
            "ExecStart={ argv[]=/usr/bin/env PATH=/usr/bin:/retreat/bin x ; }",
            "ExecCondition={ argv[]=/bin/test -d /retreat/up ; }",
        ] {
            assert!(holds("quiet.service", said), "{said}");
        }
        assert!(!holds(
            "quiet.service",
            "ExecStart={ argv[]=/bin/x -v/srv/data:/data relative/retreat ; }"
        ));
        assert!(!holds("desk@korpi.service", "WorkingDirectory=/srv/desk"));
        assert!(!holds("desk@korpi.service", "WorkingDirectory=~"));
        // A neighbour of a root is not under it, nor a word that only
        // starts like one.
        assert!(!holds(
            "retreats.service",
            "WorkingDirectory=/home/u/taverns"
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_into_a_root_is_followed() {
        let dir = std::env::temp_dir().join(format!("ahjo-private-link-{}", std::process::id()));
        let root = dir.join("hideaway");
        std::fs::create_dir_all(&root).unwrap();
        let link = dir.join("open-looking");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&root, &link).unwrap();
        let said = format!("WorkingDirectory={}", link.display());
        assert!(holds(
            std::slice::from_ref(&root),
            None,
            "quiet.service",
            &said
        ));
        // A link whose target is not there yet: its parent is resolved.
        let said = format!("ExecStartPost=/bin/x {}/later/out.log", link.display());
        assert!(holds(
            std::slice::from_ref(&root),
            None,
            "quiet.service",
            &said
        ));
        std::fs::remove_dir_all(dir).unwrap();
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
    fn a_description_names_no_private_path() {
        let roots = vec![PathBuf::from("/home/u/tavern"), PathBuf::from("/retreat")];
        let home = Some(Path::new("/home/u"));
        let hide = |text: &str, roots: Option<&[PathBuf]>| hide_paths_in(text, roots, home);
        assert_eq!(
            hide(
                "Sweep  /retreat/drop --dir=~/tavern/x into /srv/out",
                Some(&roots)
            ),
            "Sweep  a private workspace's file a private workspace's file into /srv/out"
        );
        assert_eq!(hide("Nightly backup", Some(&roots)), "Nightly backup");
        assert_eq!(
            hide("Copy /srv/a to /retreats", None),
            "Copy a private workspace's file to a private workspace's file"
        );
        assert!(names_a_path("/usr/bin/true", home));
        assert!(names_a_path("run x --in=~/notes", home));
        assert!(!names_a_path("Back up the desk", home));
    }

    #[test]
    fn a_missing_or_broken_list_is_an_error() {
        let dir = std::env::temp_dir().join(format!("ahjo-private-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let list = dir.join("private-workspaces.json");
        assert!(roots(&list, None).unwrap_err().ends_with("is missing"));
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
        // No error quotes a root: only the list's file is named.
        let why = roots(&list, None).unwrap_err();
        assert!(!why.contains("tavern"), "{why}");
        std::fs::write(&list, r#"{"roots": [{"path": 7, "x": "/retreat"}]}"#).unwrap();
        let why = roots(&list, Some(Path::new("/home/u"))).unwrap_err();
        assert!(why.starts_with(&list.display().to_string()), "{why}");
        std::fs::write(&list, r#"{"roots": [{"path": ["/retreat"]}]}"#).unwrap();
        let why = roots(&list, Some(Path::new("/home/u"))).unwrap_err();
        assert!(!why.contains("retreat"), "{why}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
