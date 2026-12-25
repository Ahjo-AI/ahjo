//! Private workspaces' units: they show by name, state and description,
//! but their logs are never read for anyone. A description names no path
//! of theirs, and a transient one's, which is its command line, is not
//! said. The roots are those of the list `[host] private_workspaces`
//! names, such as the one Context Citadel's transcript readers share,
//! which the terminals area also reads to keep private sessions' screens
//! out of reports:
//!
//! ```json
//! {"roots": [{"path": "~/tavern"}, {"path": "/retreat"}]}
//! ```
//!
//! A unit is private when its name holds a root's folder name as one of
//! its words (`desk@retreat`, `tavern-backup`), or when what systemd says
//! of it (its unit file and drop-ins, folders, environment files or
//! commands) names a path at or below a root. With no list named no unit
//! is private. A list that is named but is missing or does not read makes
//! every unit private, so a broken list hides logs rather than shows them.

use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::{collections::VecDeque, ffi::OsString, path::Component};

#[cfg(target_os = "linux")]
use ahjo_host_contract::record::PRIVATE_FOLDER;
use serde::Deserialize;

#[derive(Deserialize)]
struct List {
    roots: Vec<Root>,
}

#[derive(Deserialize)]
struct Root {
    path: String,
}

/// The private roots `list` names, a leading `~/` under `home`; none when
/// no list is named, and an error when the list named is missing or does
/// not read, since then no unit can be told not to be private.
pub fn roots(list: Option<&Path>, home: Option<&Path>) -> Result<Vec<PathBuf>, String> {
    let Some(list) = list else {
        return Ok(vec![]);
    };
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
/// `roots` come with their real paths ([`with_real`]), resolved once by
/// the caller for every unit it asks of.
pub fn holds(roots: &[PathBuf], home: Option<&Path>, name: &str, said: &str) -> bool {
    let words: Vec<&str> = name
        .split(['@', '-', '_', '.'])
        .filter(|w| !w.is_empty())
        .collect();
    let under = |p: &Path| roots.iter().any(|r| p.starts_with(r));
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
    if paths.iter().any(|p| under(p)) {
        return true;
    }
    paths.iter().any(|p| resolved(p).is_some_and(|r| under(&r)))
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
/// none when not named, and the home a `~/` in it is read under.
#[derive(Clone, Debug, Default)]
pub struct PrivateList {
    pub list: Option<PathBuf>,
    pub home: Option<PathBuf>,
}

impl PrivateList {
    /// The roots it names, with their real paths ([`with_real`]); none
    /// while it does not read.
    pub fn roots(&self) -> Option<Vec<PathBuf>> {
        roots(self.list.as_deref(), self.home.as_deref())
            .ok()
            .map(with_real)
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

/// The project folder of a process working in `cwd`, as the records keep
/// it: the nearest folder at or above it that holds a Beads store
/// (`.beads/metadata.json`; a bare `.beads` folder is no store). In a
/// private workspace, or in any folder while `list` does not read, it is
/// [`PRIVATE_FOLDER`], told by comparing paths: nothing at or above `cwd`
/// is looked at, and its path is not said.
#[cfg(target_os = "linux")]
pub(crate) fn project_folder(cwd: &Path, list: &PrivateList) -> Result<String, String> {
    if under(list.roots().as_deref(), cwd) {
        return Ok(PRIVATE_FOLDER.into());
    }
    cwd.ancestors()
        .find(|folder| folder.join(".beads/metadata.json").is_file())
        .map(|folder| folder.to_string_lossy().into_owned())
        .ok_or_else(|| "its working folder is in no project".into())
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

/// What is kept out of reads and words: the roots of the shared list,
/// as [`roots`] reads it. A path in one is never looked at
/// ([`Private::real`]), and words that name one say `[private]` in its
/// place ([`Private::scrub`]).
///
/// A list that is missing or does not read fails closed: every path is
/// taken as private, so nothing is looked at and every path in words is
/// said as `[private]`.
///
/// In words, a root is found as written, as its real path when it is a
/// link, and, under the home, as `~/…` and `~user/…`. A path elsewhere
/// that links into a root is named as written: words are never resolved
/// on disk.
#[derive(Clone, Debug)]
pub(crate) struct Private {
    roots: Vec<PathBuf>,
    /// Each root as words may write it: as it is, and `~/…` and `~user/…`
    /// for one under the home.
    written: Vec<String>,
    /// Why the list did not read: then every path is private.
    unread: Option<String>,
    /// The names of the sessions in a private workspace, as [`decoded`]
    /// gives them; or why they could not be listed.
    sessions: Result<Vec<String>, String>,
}

/// Why a path has no real path to give.
#[cfg(unix)]
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Unreal {
    /// It is, or leads into, a private folder.
    Private,
    /// It does not exist, or cannot be read.
    Missing,
}

/// What a private path is replaced with in a program's words.
const SAID: &str = "[private]";
/// What ends a path in words: a quote or the line's end. A space does
/// not, as a folder's name may hold one.
const QUOTES: &str = "'\"`";
/// The most links followed in one path, as Linux allows.
#[cfg(unix)]
const LINKS: usize = 40;

impl Private {
    /// The roots `list` names, a leading `~/` under `home`, each also as
    /// its real path when it is a link; none when no list is named; or,
    /// when the list named does not read, every path. Only the list and
    /// the roots themselves are looked at.
    pub(crate) fn read(list: Option<&Path>, home: Option<&Path>) -> Private {
        let Some(list) = list else {
            return Private::of(vec![], home);
        };
        match roots(Some(list), home) {
            Ok(listed) => Private::of(with_real(listed), home),
            // Only whether the list is there: what it holds, or a root it
            // names that does not read, is not repeated.
            Err(_) => Private {
                roots: vec![],
                written: vec![],
                unread: Some(match list.exists() {
                    true => format!("{} does not read as a list of roots", list.display()),
                    false => format!("{} is missing", list.display()),
                }),
                sessions: Ok(vec![]),
            },
        }
    }

    /// No root: words left as they are, for a caller that hides what
    /// needs hiding itself.
    #[cfg(unix)]
    pub(crate) fn none() -> Private {
        Private::of(vec![], None)
    }

    /// Just `roots`, for a test.
    #[cfg(test)]
    pub(crate) fn of_roots(roots: Vec<PathBuf>) -> Private {
        Private::of(roots, None)
    }

    /// `roots`, each also as words write it under `home`.
    fn of(roots: Vec<PathBuf>, home: Option<&Path>) -> Private {
        let mut written = vec![];
        let user = home.and_then(Path::file_name).and_then(|u| u.to_str());
        for root in &roots {
            let Some(text) = root.to_str() else { continue };
            written.push(text.to_owned());
            let Some(rest) = home
                .and_then(|h| root.strip_prefix(h).ok())
                .and_then(Path::to_str)
            else {
                continue;
            };
            written.push(format!("~/{rest}"));
            if let Some(user) = user {
                written.push(format!("~{user}/{rest}"));
            }
        }
        Private {
            roots,
            written,
            unread: None,
            sessions: Ok(vec![]),
        }
    }

    /// Whether no workspace is private: the list reads and names none, or
    /// there is no list.
    pub(crate) fn is_empty(&self) -> bool {
        self.unread.is_none() && self.roots.is_empty()
    }

    /// The same, hiding the sessions `names` in a line a unit logged too;
    /// with why they could not be listed instead, every such line is hidden
    /// whole ([`Private::sessions_unread`]). A name of digits alone, as tmux
    /// gives by itself, says nothing of a workspace and stands.
    pub(crate) fn with_sessions(mut self, names: Result<Vec<String>, String>) -> Private {
        self.sessions = names.map(|names| {
            let names = names.iter().map(|name| {
                let words: Vec<&str> = name.split_whitespace().collect();
                decoded(&words.join(" "))
            });
            names
                .filter(|name| name.chars().any(char::is_alphabetic))
                .collect()
        });
        self
    }

    /// Why every line a unit logged is hidden whole, when the sessions could
    /// not be listed: to be said beside those lines, naming no private path.
    pub(crate) fn sessions_unread(&self) -> Option<String> {
        let why = self.sessions.as_ref().err()?;
        Some(format!(
            "every line is hidden, since which sessions are private is not known: {}",
            self.scrub_words(why, &[])
        ))
    }

    /// Why the list did not read, when it did not: its path, never what
    /// it holds.
    #[cfg(unix)]
    pub(crate) fn unread(&self) -> Option<&str> {
        self.unread.as_deref()
    }

    /// The roots, to tell a reading taken under other ones; none while
    /// the list is unread.
    #[cfg(unix)]
    pub(crate) fn roots(&self) -> Option<&[PathBuf]> {
        self.unread.is_none().then_some(self.roots.as_slice())
    }

    /// Whether `path`, as written, is in a private folder: every path is
    /// while the list is unread.
    #[cfg(unix)]
    pub(crate) fn holds(&self, path: &Path) -> bool {
        self.unread.is_some() || self.roots.iter().any(|root| path.starts_with(root))
    }

    /// `path` with every link resolved, as `realpath` gives it, without
    /// ever looking at anything in a private folder: each step is checked
    /// before it is read.
    #[cfg(unix)]
    pub(crate) fn real(&self, path: &Path) -> Result<PathBuf, Unreal> {
        let mut todo: VecDeque<OsString> = parts(path);
        let mut real = PathBuf::from("/");
        let mut links = 0;
        while let Some(part) = todo.pop_front() {
            if part == "/" {
                real = PathBuf::from("/");
                continue;
            }
            if part == ".." {
                real.pop();
                continue;
            }
            let next = real.join(&part);
            if self.holds(&next) {
                return Err(Unreal::Private);
            }
            let kind = std::fs::symlink_metadata(&next).map_err(|_| Unreal::Missing)?;
            if !kind.file_type().is_symlink() {
                real = next;
                continue;
            }
            links += 1;
            if links > LINKS {
                return Err(Unreal::Missing);
            }
            let target = std::fs::read_link(&next).map_err(|_| Unreal::Missing)?;
            for (at, part) in parts(&target).into_iter().enumerate() {
                todo.insert(at, part);
            }
        }
        if self.holds(&real) {
            return Err(Unreal::Private);
        }
        Ok(real)
    }

    /// `text` with every path in a private folder replaced by `[private]`,
    /// from where the root starts to the next quote or the line's end (a
    /// quoted path to its closing quote). While the list is unread every
    /// path is private: from the start of each word holding a `/` (so a
    /// relative path's first folder and `~user` go too).
    pub(crate) fn scrub(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = self.next_path(rest) {
            let opener = rest[..start]
                .chars()
                .next_back()
                .filter(|c| QUOTES.contains(*c));
            let end = rest[start..]
                .find(|c: char| c == '\n' || opener.map_or(QUOTES.contains(c), |q| c == q))
                .map_or(rest.len(), |len| start + len);
            out.push_str(&rest[..start]);
            out.push_str(SAID);
            rest = &rest[end..];
        }
        out.push_str(rest);
        out
    }

    /// `text`, a line a unit logged, with its private paths hidden as
    /// [`Private::scrub`] hides them, and each word (between spaces) that
    /// holds a root's folder name said as `[private]`: a log can name a
    /// private workspace without a path, as a unit's or a session's name
    /// does (`retreat-grok`, `"desk@tavern"`). Both are compared as
    /// [`plain`] gives them, so neither case, escapes nor punctuation
    /// hide a name; a word that only holds one (`retreats`) goes too.
    /// A private session's name ([`Private::with_sessions`]) can be any
    /// word, so it is hidden only where it stands whole: `notes` hides
    /// `"notes":`, not `footnotes`.
    pub(crate) fn scrub_log(&self, text: &str) -> String {
        match &self.sessions {
            Ok(sessions) => self.scrub_words(text, sessions),
            Err(_) => SAID.into(),
        }
    }

    /// [`Private::scrub_log`], hiding the names in `sessions`.
    fn scrub_words(&self, text: &str, sessions: &[String]) -> String {
        let text = self.scrub(text);
        let mut names: Vec<String> = self
            .roots
            .iter()
            .filter_map(|r| r.file_name()?.to_str())
            .map(plain)
            .filter(|n| !n.is_empty())
            .collect();
        names.dedup();
        if names.is_empty() && sessions.is_empty() {
            return text;
        }
        let pieces: Vec<&str> = text.split_inclusive(char::is_whitespace).collect();
        let words: Vec<&str> = pieces
            .iter()
            .map(|piece| piece.trim_end_matches(char::is_whitespace))
            .collect();
        let mut hidden: Vec<bool> = words
            .iter()
            .map(|word| {
                let word = plain(word);
                names.iter().any(|name| word.contains(name.as_str()))
            })
            .collect();
        let said: Vec<String> = words.iter().map(|word| decoded(word)).collect();
        for name in sessions {
            // A name of several words stands over as many.
            for many in 1..=name.split(' ').count() {
                for (at, window) in said.windows(many).enumerate() {
                    if stands_in(&window.join(" "), name) {
                        hidden[at..at + many].fill(true);
                    }
                }
            }
        }
        let mut out = String::with_capacity(text.len());
        for ((piece, word), hidden) in pieces.iter().zip(&words).zip(hidden) {
            match hidden {
                true => {
                    out.push_str(SAID);
                    out.push_str(&piece[word.len()..]);
                }
                false => out.push_str(piece),
            }
        }
        out
    }

    /// Where the first private path in `text` starts.
    fn next_path(&self, text: &str) -> Option<usize> {
        if self.unread.is_some() {
            let slash = text.find('/')?;
            let word = text[..slash]
                .char_indices()
                .rev()
                .find(|(_, c)| c.is_whitespace() || QUOTES.contains(*c))
                .map_or(0, |(at, c)| at + c.len_utf8());
            return Some(word);
        }
        self.written
            .iter()
            .filter_map(|w| text.find(w.as_str()))
            .min()
    }
}

/// Whether `name` is in `text` with no letter or digit against it.
fn stands_in(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

/// `word` as a name is compared: [`decoded`], and only its letters and
/// digits kept. `Retreat\x2dGrok`, `retreat%2Dgrok` and `"retreat-grok"`
/// are all `retreatgrok`.
fn plain(word: &str) -> String {
    let mut word = decoded(word);
    word.retain(char::is_alphanumeric);
    word
}

/// `word` with its `\xNN` and `%NN` escapes decoded, in lowercase.
fn decoded(word: &str) -> String {
    let bytes = word.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |at: usize| {
            word.get(at..at + 2)
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        };
        let escape = match bytes[i] {
            b'%' => hex(i + 1).map(|b| (b, 3)),
            b'\\' if bytes.get(i + 1) == Some(&b'x') => hex(i + 2).map(|b| (b, 4)),
            _ => None,
        };
        match escape {
            Some((byte, len)) => {
                decoded.push(byte);
                i += len;
            }
            None => {
                decoded.push(bytes[i]);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&decoded).to_lowercase()
}

/// A path's parts as [`Private::real`] walks them: `/` for the root, and
/// no `.`.
#[cfg(unix)]
fn parts(path: &Path) -> VecDeque<OsString> {
    path.components()
        .filter_map(|c| match c {
            Component::RootDir | Component::Prefix(_) => Some(OsString::from("/")),
            Component::CurDir => None,
            Component::ParentDir => Some(OsString::from("..")),
            Component::Normal(name) => Some(name.to_owned()),
        })
        .collect()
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
            &with_real(vec![root.clone()]),
            None,
            "quiet.service",
            &said
        ));
        // A link whose target is not there yet: its parent is resolved.
        let said = format!("ExecStartPost=/bin/x {}/later/out.log", link.display());
        assert!(holds(
            &with_real(vec![root.clone()]),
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
        assert_eq!(roots(None, None), Ok(vec![]), "no list named, no root");
        assert!(
            roots(Some(&list), None)
                .unwrap_err()
                .ends_with("is missing")
        );
        std::fs::write(
            &list,
            r#"{"roots": [{"path": "~/tavern"}, {"path": "/retreat"}]}"#,
        )
        .unwrap();
        assert_eq!(
            roots(Some(&list), Some(Path::new("/home/u"))),
            Ok(vec![
                PathBuf::from("/home/u/tavern"),
                PathBuf::from("/retreat")
            ])
        );
        // No error quotes a root: only the list's file is named.
        let why = roots(Some(&list), None).unwrap_err();
        assert!(!why.contains("tavern"), "{why}");
        std::fs::write(&list, r#"{"roots": [{"path": 7, "x": "/retreat"}]}"#).unwrap();
        let why = roots(Some(&list), Some(Path::new("/home/u"))).unwrap_err();
        assert!(why.starts_with(&list.display().to_string()), "{why}");
        std::fs::write(&list, r#"{"roots": [{"path": ["/retreat"]}]}"#).unwrap();
        let why = roots(Some(&list), Some(Path::new("/home/u"))).unwrap_err();
        assert!(!why.contains("retreat"), "{why}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[cfg(all(test, unix))]
mod hidden_tests {
    use super::*;

    fn private_in(dir: &Path) -> Private {
        Private::of(
            vec![dir.join("tavern"), PathBuf::from("/retreat")],
            Some(dir),
        )
    }

    #[test]
    fn a_link_into_a_private_folder_is_refused_before_it_is_followed() {
        let dir = std::env::temp_dir().join(format!("ahjo-private-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("tavern/bin")).unwrap();
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::os::unix::fs::symlink(dir.join("tavern/bin"), dir.join("hidden")).unwrap();
        std::os::unix::fs::symlink("../bin", dir.join("bin/up")).unwrap();
        let private = private_in(&dir);
        assert_eq!(private.real(&dir.join("hidden")), Err(Unreal::Private));
        assert_eq!(private.real(&dir.join("tavern/bin")), Err(Unreal::Private));
        assert_eq!(private.real(&dir.join("bin/up")), Ok(dir.join("bin")));
        assert_eq!(private.real(&dir.join("none")), Err(Unreal::Missing));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A private path goes whole: to its closing quote when quoted, else
    /// to the next quote or the line's end, as a folder's name may hold a
    /// space; written from the home, too.
    #[test]
    fn private_paths_are_scrubbed_from_what_programs_say() {
        let private = private_in(Path::new("/home/u"));
        assert_eq!(
            private
                .scrub("cannot open '/retreat/My Plans/x': denied\nand /home/u/tavern/a b c\nok"),
            "cannot open '[private]': denied\nand [private]\nok"
        );
        assert_eq!(
            private.scrub("in ~/tavern/notes and \"~u/tavern/x y\" here"),
            "in [private]\"[private]\" here"
        );
        assert_eq!(
            private.scrub("nothing here, /srv/x"),
            "nothing here, /srv/x"
        );
    }
}

#[cfg(all(test, unix))]
mod list_tests {
    use super::*;

    /// The roots are the shared list's: a planted root is private, and
    /// the old fixed ones are not unless the list names them.
    #[test]
    fn the_roots_are_the_lists() {
        let dir = ahjo_testkit::fresh_dir("software-private-list");
        let list = dir.join("private-workspaces.json");
        std::fs::write(&list, r#"{"roots": [{"path": "~/planted"}]}"#).unwrap();
        let private = Private::read(Some(&list), Some(&dir));
        assert!(private.unread().is_none());
        assert!(private.holds(&dir.join("planted/bin")));
        assert!(
            !private.holds(Path::new("/retreat/x")),
            "only what the list names"
        );
        let said = format!("'{}/planted/key' and /usr/bin/x", dir.display());
        assert_eq!(private.scrub(&said), "'[private]' and /usr/bin/x");
    }

    /// With no list named nothing is private, and nothing is hidden.
    #[test]
    fn no_list_named_makes_no_path_private() {
        let private = Private::read(None, Some(Path::new("/home/u")));
        assert!(private.unread().is_none());
        assert_eq!(private.roots(), Some(&[][..]));
        assert!(!private.holds(Path::new("/home/u/tavern")));
        assert_eq!(private.scrub("in /home/u/x"), "in /home/u/x");
    }

    /// A list that does not read hides every path and probes nothing.
    #[test]
    fn an_unread_list_makes_every_path_private() {
        let dir = ahjo_testkit::fresh_dir("software-private-unread");
        let private = Private::read(Some(&dir.join("missing.json")), Some(&dir));
        assert!(
            private
                .unread()
                .is_some_and(|why| why.ends_with("missing.json is missing"))
        );
        assert!(private.holds(Path::new("/usr/bin")));
        assert_eq!(private.real(Path::new("/usr/bin")), Err(Unreal::Private));
        assert_eq!(
            private.scrub("file wsl.conf: differs from wsl/wsl.conf\n~u/x and 'a/b' ok"),
            "file wsl.conf: differs from [private]\n[private]'[private]' ok"
        );
    }
}

#[cfg(all(test, unix))]
mod why_tests {
    use super::*;

    /// A list that is there and does not read is not quoted.
    #[test]
    fn a_broken_list_is_not_quoted() {
        let dir = ahjo_testkit::fresh_dir("software-private-broken");
        let list = dir.join("list.json");
        std::fs::write(&list, r#"{"roots": [{"path": "~/secret-name"}]}"#).unwrap();
        let private = Private::read(Some(&list), None);
        let why = private.unread().expect("no home for ~");
        assert!(!why.contains("secret-name"), "{why}");
        assert!(
            why.ends_with("list.json does not read as a list of roots"),
            "{why}"
        );
    }
}

#[cfg(test)]
mod log_tests {
    use super::*;

    /// A log line names a private workspace by path, ~ form or name, in
    /// whatever case, escape or punctuation: each word that does is
    /// hidden, and the rest of the line stands.
    #[test]
    fn a_log_line_names_no_private_workspace() {
        let private = Private::of(
            vec![PathBuf::from("/home/u/tavern"), PathBuf::from("/retreat")],
            Some(Path::new("/home/u")),
        );
        assert_eq!(
            private.scrub_log("TOTEM-02 retreat-grok: working"),
            "TOTEM-02 [private] working"
        );
        for word in [
            "\"retreat-grok\"",
            "<retreat-grok>",
            "#retreat",
            "retreat+grok",
            "retreat\\x2dgrok",
            "retreat%2Dgrok",
            "retreat's",
            "RetreatGrok",
            "retreat2",
            "retreats",
            "(desk@Tavern.service)",
            "{\"session\":\"retreat_x\"}",
        ] {
            assert_eq!(
                private.scrub_log(&format!("seen {word} now")),
                "seen [private] now",
                "{word}"
            );
        }
        assert_eq!(
            private.scrub_log("opened ~/tavern/My Notes/x.md"),
            "opened [private]"
        );
        assert_eq!(
            private.scrub_log("wrote '/retreat/a b' and /srv/x; trees stay"),
            "wrote '[private]' and /srv/x; trees stay"
        );
    }

    /// A private session's name is hidden though it holds no root's folder
    /// name, and words that only hold it stand.
    #[test]
    fn a_log_line_names_no_private_session() {
        let named = |names: Result<Vec<&str>, &str>| {
            let names = names.map(|names| names.into_iter().map(String::from).collect());
            let names = names.map_err(String::from);
            Private::of(vec![PathBuf::from("/retreat")], None).with_sessions(names)
        };
        let private = named(Ok(vec!["notes", "Quiet-Helper", "my  plan", "3"]));
        for (line, said) in [
            (
                "TOTEM-02 quiet-helper: working",
                "TOTEM-02 [private] working",
            ),
            ("{\"session\":\"Quiet\\x2dHelper\"} now", "[private] now"),
            ("Notes footnotes notes", "[private] footnotes [private]"),
            ("on my plan, my planet", "on [private] [private] my planet"),
            ("exit status 3", "exit status 3"),
        ] {
            assert_eq!(private.scrub_log(line), said);
        }
        assert_eq!(private.sessions_unread(), None);
        // Not known, every line is hidden, and why names nothing private.
        let unknown = named(Err("no answer from '/retreat/tmux.sock' of retreat-grok"));
        assert_eq!(unknown.scrub_log("quiet-helper works"), "[private]");
        let why = unknown.sessions_unread().unwrap();
        let said = "not known: no answer from '[private]' of [private]";
        assert!(why.ends_with(said), "{why}");
    }

    /// A root whose folder name has parts is found by them all together.
    #[test]
    fn a_hyphenated_root_is_found_however_it_is_written() {
        let private = Private::of(vec![PathBuf::from("/srv/my-tavern")], None);
        for word in [
            "my-tavern",
            "My_Tavern",
            "mytavern2",
            "\"my\\x2dtavern\"",
            "my%2Dtavern",
            "my\\x2Dtavern",
            "my-ta%76ern",
        ] {
            assert_eq!(private.scrub_log(word), "[private]", "{word}");
        }
        assert_eq!(private.scrub_log("my tavern"), "my tavern");
    }
}
