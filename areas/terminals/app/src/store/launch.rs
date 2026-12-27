//! The launcher's rules, kept apart from its view so they can be tested.
//! `command_line` must build exactly what the node types into the new
//! session (`src/launch.rs`): the preview is a promise, but for the hooks
//! Notify adds, which its own switch stands for.

use ahjo_app_kit::text::fuzzy;
use ahjo_terminals_contract::commands::ProjectSummary;
use ahjo_terminals_contract::{Outcome, Session, Untaken};

/// What a launch types into the new session's shell. Empty for the shell.
pub fn command_line(command: &str, flags: &str) -> String {
    let (c, f) = (command.trim(), flags.trim());
    match (c.is_empty(), f.is_empty()) {
        (true, _) => String::new(),
        (false, true) => c.into(),
        (false, false) => format!("{c} {f}"),
    }
}

/// Input waiting for a pane, in the order it came.
#[derive(Debug, PartialEq, Eq)]
pub enum HeldInput {
    Keys(Vec<u8>),
    Paste(String),
}

/// Keys typed for a session a launch has asked for, before it takes them.
pub struct HeldKeys {
    /// A shell was launched, not an agent: it takes the keys themselves.
    pub shell: bool,
    /// The words for the agent, until they are sent: `\r` is an Enter, `\n`
    /// a line break that sends nothing (Alt+Enter, Ctrl+J, or pasted).
    text: String,
    /// A shell's keys; for an agent, those typed after the words that were
    /// sent, which follow them or go nowhere with them.
    pub rest: Vec<HeldInput>,
    /// The editable line after the last Enter includes clipboard text.
    pasted: bool,
}

impl HeldKeys {
    pub fn new(shell: bool) -> HeldKeys {
        HeldKeys {
            shell,
            text: String::new(),
            rest: vec![],
            pasted: false,
        }
    }

    /// Before an agent starts, its first message is still being edited.
    /// A shell or an agent with that message on its way takes each paste
    /// in turn among the keys.
    pub fn paste(&mut self, line: &str, sent: bool) {
        if self.shell || sent {
            self.rest.push(HeldInput::Paste(line.into()));
        } else {
            self.text.push_str(line);
            self.pasted = true;
        }
    }

    /// Holds one key. True for a Ctrl+C typed once the
    /// words are `sent`: the node must hear it, to give them up.
    pub fn hold(&mut self, bytes: &[u8], sent: bool) -> bool {
        let stops = sent && bytes == b"\x03";
        if stops {
            self.rest.clear();
        } else if self.shell || sent {
            // Enter first of all is the launch pressed twice.
            if self.shell && self.rest.is_empty() && bytes == b"\r" {
                return false;
            }
            match self.rest.last_mut() {
                Some(HeldInput::Keys(keys)) => keys.extend_from_slice(bytes),
                _ => self.rest.push(HeldInput::Keys(bytes.into())),
            }
        } else {
            type_into(&mut self.text, bytes);
            if bytes == b"\r" || self.text.is_empty() {
                self.pasted = false;
            }
        }
        stops
    }

    /// The words to send now and whether Enter follows, `None` for none.
    /// What was typed after the last Enter is a line still being written:
    /// it follows as keys.
    pub fn send(&mut self) -> Option<(String, bool)> {
        let text = std::mem::take(&mut self.text);
        let (words, enter) = match text.rsplit_once('\r') {
            Some((lines, rest)) => {
                if !rest.is_empty() {
                    self.rest.push(if self.pasted {
                        HeldInput::Paste(rest.into())
                    } else {
                        HeldInput::Keys(rest.into())
                    });
                }
                let lines = lines.trim_end_matches(['\r', '\n']);
                (lines.replace('\r', "\n"), true)
            }
            None => (text, false),
        };
        (!words.is_empty()).then_some((words, enter))
    }
}

/// Edits `text`, the words held for a session that is still starting, as a
/// line editor would: one key's bytes, or pasted text. Enter counts, but not
/// first of all: that is the launch pressed twice. A key with
/// nothing to do on a line being written (an arrow, Escape) is left out.
fn type_into(text: &mut String, bytes: &[u8]) {
    match bytes {
        b"\r" | b"\n" | b"\x1b\r" if text.is_empty() => {}
        b"\r" => text.push('\r'),
        b"\n" | b"\x1b\r" => text.push('\n'),
        b"\x7f" => {
            text.pop();
        }
        // Ctrl+W, Ctrl+Backspace and Alt+Backspace take a word.
        b"\x17" | b"\x08" | b"\x1b\x7f" => {
            let kept = text.trim_end();
            let word = kept.trim_end_matches(|c: char| !c.is_whitespace()).len();
            text.truncate(word);
        }
        // Ctrl+C and Ctrl+U take it all.
        b"\x03" | b"\x15" => text.clear(),
        [0x1b, ..] | [0..0x20] => {}
        _ => {
            let pasted = String::from_utf8_lossy(bytes);
            text.push_str(&pasted.replace("\r\n", "\n").replace('\r', "\n"));
        }
    }
}

/// What the user is told when the words they typed while `name` started did
/// not simply arrive, `None` when they did.
pub fn untaken(outcome: Outcome, name: &str) -> Option<String> {
    match outcome {
        Outcome::Delivered => None,
        Outcome::Failed => Some(format!(
            "{name} did not get what you typed while it started: its agent quit \
             or never started, or tmux refused it."
        )),
        Outcome::Unknown => Some(format!(
            "{name} may not have taken what you typed while it started. Look at it before you \
             type that again."
        )),
    }
}

/// What the user is told when keys typed into `name` went nowhere.
pub fn untyped(why: Untaken, name: &str) -> String {
    let why = match why {
        Untaken::AgentQuit => "its agent quit. Its shell takes what you type after a pause.",
        Untaken::GivenUp => {
            "it waited behind a text for the agent, and both were given up with Ctrl+C elsewhere."
        }
        Untaken::NoAnswer => {
            "its terminal's server did not answer. What you typed before that may still arrive, \
             so look before you press Enter."
        }
        Untaken::Refused => {
            "tmux is in a mode there, such as copy mode, or takes no input. Leave the mode and \
             paste again."
        }
    };
    format!("{name} did not get what you typed: {why}")
}

/// What Notify promises for a harness's command, `None` if the node can't
/// hook it (docs/protocol.md, Agent events): it knows Claude Code and Codex
/// by the program's name.
pub fn notify_label(command: &str) -> Option<&'static str> {
    let program = command.trim().rsplit(['/', '\\']).next()?;
    let program = program.split('.').next()?;
    match program {
        "claude" | "codex" => Some("Notify when it finishes or needs you"),
        _ => None,
    }
}

/// Why tmux would not take this name, or `None` if it would.
pub fn name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        return Some("Name the session.");
    }
    if name.chars().count() > 50 {
        return Some("At most 50 characters.");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Some("Letters, digits, _ and - only.");
    }
    None
}

/// What is wrong with a folder typed for a launch, said where it is typed
/// instead of as a failed launch: the node starts a session only in a path
/// from the root (`/`, `C:\`, `\\server`) or from home (`~`).
pub fn folder_problem(folder: &str) -> Option<&'static str> {
    let f = folder.trim();
    let windows_root = {
        let b = f.as_bytes();
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'/' | b'\\')
    };
    let fine = f.is_empty()
        || f == "~"
        || f.starts_with("~/")
        || f.starts_with("~\\")
        || f.starts_with('/')
        || f.starts_with("\\\\")
        || windows_root;
    (!fine).then_some("A folder starts with / or ~.")
}

/// The short word the launcher calls a harness by.
pub fn short(harness: &str) -> &str {
    if harness == "claude-code" {
        "claude"
    } else {
        harness
    }
}

/// The label a harness gets in the launcher.
pub fn harness_label(id: &str) -> String {
    match id {
        "claude-code" | "claude" => "Claude Code".into(),
        "codex" => "Codex".into(),
        "shell" => "Shell".into(),
        "pi" => "Pi".into(),
        "grok-build" | "grok" => "Grok Build".into(),
        "antigravity" | "agy" => "Antigravity".into(),
        "freehand" => "Freehand".into(),
        other => {
            let mut c = other.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        }
    }
}

/// The node a launcher launches on: the one picked, while the app still
/// knows it, else the serving node.
pub fn launch_node(
    picked: Option<&str>,
    here: Option<&str>,
    known: impl Fn(&str) -> bool,
) -> Option<String> {
    picked.filter(|n| known(n)).or(here).map(str::to_string)
}

/// What the Folder field's list holds, as CHROTE's FolderField decides it:
/// the offered folders until something is typed; for a path, the folders
/// under the folder typed so far; for a fragment, the offered folders and
/// the node's projects it matches.
#[derive(Debug, PartialEq)]
pub enum FolderList {
    Offered,
    Matching,
    /// `dir` ends in its separator; `segment` is what follows it.
    Inside {
        dir: String,
        segment: String,
    },
}

/// A path the node can list: `/…`, a drive (`C:\…`, `C:/…`) or under
/// the home folder (`~/…`), which the node reads as its user's.
fn absolute(value: &str) -> bool {
    let b = value.as_bytes();
    value.starts_with('/')
        || value.starts_with("~/")
        || value.starts_with("~\\")
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'/' | b'\\'))
}

pub fn folder_list(value: &str, editing: bool) -> FolderList {
    if !editing || value.is_empty() {
        FolderList::Offered
    } else if absolute(value) {
        let cut = value.rfind(['/', '\\']).map_or(0, |i| i + 1);
        FolderList::Inside {
            dir: value[..cut].to_string(),
            segment: value[cut..].to_string(),
        }
    } else {
        FolderList::Matching
    }
}

/// A row of the Folder field's list: the folder, and what Tab writes, which
/// for a listed folder ends in its separator so the next Tab lists inside.
#[derive(Debug, Default, PartialEq)]
pub struct Suggestion {
    pub path: String,
    pub complete: String,
    /// The letters of `path` (character indices) that what was typed found
    /// it by, to be marked.
    pub at: Vec<usize>,
    /// A few dim words at the row's end: why the project there is not
    /// simply active ([`project_note`]).
    pub note: Option<String>,
}

/// The folders in `dir` whose name starts with `segment`, case aside, in
/// the listing's order with dot-folders last.
pub fn inside(dir: &str, segment: &str, folders: &[String]) -> Vec<Suggestion> {
    let wanted = segment.to_lowercase();
    let sep = if dir.ends_with('\\') { '\\' } else { '/' };
    let names = folders
        .iter()
        .filter(|n| n.to_lowercase().starts_with(&wanted));
    let (dotted, plain): (Vec<&String>, Vec<&String>) = names.partition(|n| n.starts_with('.'));
    plain
        .into_iter()
        .chain(dotted)
        .map(|n| {
            let from = dir.chars().count();
            Suggestion {
                path: format!("{dir}{n}"),
                complete: format!("{dir}{n}{sep}"),
                at: (from..from + segment.chars().count()).collect(),
                note: None,
            }
        })
        .collect()
}

/// The Folder field's value that lists what is in `folder`: the folder
/// with its separator after it, as a click on its row writes it.
pub fn inside_of(folder: &str) -> String {
    if folder.ends_with(['/', '\\']) {
        return folder.to_string();
    }
    let sep = if folder.contains('\\') && !folder.contains('/') {
        '\\'
    } else {
        '/'
    };
    format!("{folder}{sep}")
}

/// The folder in `dir` that typing `segment` leads to, written as Tab
/// completes it: the one named so, or the only one whose name starts so,
/// case aside. None for an empty segment or several candidates.
pub fn leads_to(dir: &str, segment: &str, folders: &[String]) -> Option<String> {
    if segment.is_empty() {
        return None;
    }
    let rows = inside(dir, segment, folders);
    let exact = format!("{dir}{segment}");
    let named = rows.iter().find(|r| r.path == exact).or_else(|| {
        let exact = exact.to_lowercase();
        rows.iter().find(|r| r.path.to_lowercase() == exact)
    });
    let row = match named {
        Some(row) => row,
        None if rows.len() == 1 => &rows[0],
        None => return None,
    };
    Some(row.complete.clone())
}

/// Rank the last two path segments with the app's one forgiving search
/// ([`fuzzy`]), keeping input order on ties.
pub fn matching(fragment: &str, offered: &[String]) -> Vec<Suggestion> {
    if fragment.trim().is_empty() {
        return vec![];
    }
    let mut found: Vec<(&String, fuzzy::Hit)> = offered
        .iter()
        .filter_map(|path| {
            let (tail, at) = last_two(path);
            let hit = fuzzy::find(fragment, &tail)?;
            let marks = hit.at.iter().filter_map(|&i| at.get(i).copied()).collect();
            Some((
                path,
                fuzzy::Hit {
                    score: hit.score,
                    at: marks,
                },
            ))
        })
        .collect();
    found.sort_by_key(|entry| std::cmp::Reverse(entry.1.score));
    found
        .into_iter()
        .map(|(f, hit)| Suggestion {
            path: f.clone(),
            complete: f.clone(),
            at: hit.at,
            note: None,
        })
        .collect()
}

/// The last two names of `path`, joined by `/`, as a fragment searches
/// them, with where each of their characters stands in `path`.
fn last_two(path: &str) -> (String, Vec<usize>) {
    let mut parts: Vec<(usize, &str)> = vec![];
    let mut from = 0;
    for part in path.split(['/', '\\']) {
        if !part.is_empty() {
            parts.push((from, part));
        }
        from += part.chars().count() + 1;
    }
    let mut tail = String::new();
    let mut at = vec![];
    for (n, (from, part)) in parts[parts.len().saturating_sub(2)..].iter().enumerate() {
        if n > 0 {
            tail.push('/');
            at.push(from - 1);
        }
        tail.push_str(part);
        at.extend(*from..from + part.chars().count());
    }
    (tail, at)
}

/// A folder as the launcher writes it: under `home`, the node's own home
/// folder, it starts with `~`, so `/home/me/work` and `~/work` are one
/// folder and read as the shorter. Other folders stay as they are.
pub fn tilde(folder: &str, home: Option<&str>) -> String {
    let home = home.map(|h| h.trim_end_matches(['/', '\\']));
    match home.filter(|h| !h.is_empty()) {
        Some(home) if folder == home => "~".into(),
        Some(home) => match folder.strip_prefix(home) {
            Some(rest) if rest.starts_with(['/', '\\']) => format!("~{rest}"),
            _ => folder.to_string(),
        },
        None => folder.to_string(),
    }
}

/// What a fragment searches: the offered folders first, so they win ties,
/// then the node's projects not already among them, each written as
/// [`tilde`] writes it. A folder written with a closing separator, as Tab
/// completes it, is the same folder.
pub fn searched(offered: &[String], projects: &[String], home: Option<&str>) -> Vec<String> {
    let same = |f: &str| f.trim_end_matches(['/', '\\']).to_string();
    let mut all: Vec<String> = Vec::new();
    for folder in offered.iter().chain(projects) {
        let folder = tilde(folder, home);
        if !all.iter().any(|a| same(a) == same(&folder)) {
            all.push(folder);
        }
    }
    all
}

/// What a project's row says at its end: that it is paused or retired, or
/// that its store could not be read, and why; nothing for an active one.
pub fn project_note(project: &ProjectSummary) -> Option<String> {
    match (&project.unreadable, project.status) {
        (Some(why), _) => Some(format!("unreadable: {why}")),
        (None, Some(status)) => Some(status.word().into()),
        (None, None) => None,
    }
}

/// Gives each row that is one of `projects` its [`project_note`]; a row
/// is a project's folder as [`tilde`] writes it under `home`, with or
/// without a closing separator.
pub fn note_projects(rows: &mut [Suggestion], projects: &[ProjectSummary], home: Option<&str>) {
    let same = |f: &str| f.trim_end_matches(['/', '\\']).to_string();
    for row in rows {
        row.note = projects
            .iter()
            .find(|p| same(&tilde(&p.path, home)) == same(&row.path))
            .and_then(project_note);
    }
}

/// The row lit before the arrows move: the best match for a fragment, and
/// none otherwise, so Enter on a typed path means that path.
pub fn first_lit(list: &FolderList, rows: usize) -> Option<usize> {
    (*list == FolderList::Matching && rows > 0).then_some(0)
}

/// Where an arrow moves the lit row among `rows`: down stops at the last;
/// up stops at the first for a fragment, and above it, at none, otherwise.
pub fn step(lit: Option<usize>, rows: usize, down: bool, list: &FolderList) -> Option<usize> {
    if rows == 0 {
        return lit;
    }
    match (lit, down) {
        (None, true) => Some(0),
        (Some(i), true) => Some((i + 1).min(rows - 1)),
        (Some(0), false) if *list != FolderList::Matching => None,
        (Some(i), false) => Some(i.saturating_sub(1)),
        (None, false) => None,
    }
}

/// How many folders of live sessions the launcher offers.
const RECENT: usize = 5;

/// The folders the launcher offers: those launched in on this device, the
/// latest first, so the first is where the next launch goes; then the
/// node's own; then the folders `user`'s live sessions sit in, the newest
/// first, at most five of them. Each is written as [`tilde`] writes it
/// under `home`, so one folder is offered once however it was named.
pub fn folders(
    launched: &[String],
    pinned: &[String],
    sessions: &[Session],
    user: &str,
    home: Option<&str>,
) -> Vec<String> {
    let mut mine: Vec<&Session> = sessions
        .iter()
        .filter(|s| s.user.as_deref().unwrap_or("") == user)
        .collect();
    mine.sort_by_key(|s| std::cmp::Reverse(s.last.unwrap_or(0)));
    let mut out: Vec<String> = Vec::new();
    for folder in launched.iter().chain(pinned) {
        let folder = tilde(folder, home);
        if !out.contains(&folder) {
            out.push(folder);
        }
    }
    let mut recent = 0;
    for cwd in mine.iter().filter_map(|s| s.cwd.as_deref().map(str::trim)) {
        if recent == RECENT {
            break;
        }
        let cwd = tilde(cwd, home);
        if !cwd.is_empty() && !out.contains(&cwd) {
            out.push(cwd);
            recent += 1;
        }
    }
    out
}

/// The harness after `now` in `all`, or before it, round at the ends;
/// none when there is no other.
pub fn neighbour(all: &[String], now: &str, down: bool) -> Option<String> {
    let n = all.len();
    let at = all.iter().position(|h| h == now)?;
    let next = if down { (at + 1) % n } else { (at + n - 1) % n };
    (next != at).then(|| all[next].clone())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_folder_clicked_lists_what_is_in_it() {
        use super::{FolderList, folder_list, inside_of};
        assert_eq!(inside_of("/srv/ahjo/"), "/srv/ahjo/");
        assert_eq!(inside_of("~/srv/ahjo"), "~/srv/ahjo/");
        assert_eq!(inside_of("~"), "~/");
        assert_eq!(inside_of("C:\\work"), "C:\\work\\");
        assert_eq!(
            folder_list(&inside_of("~/srv"), true),
            FolderList::Inside {
                dir: "~/srv/".into(),
                segment: String::new()
            }
        );
    }

    use super::*;

    #[test]
    fn tmux_name_rules() {
        assert_eq!(name_problem(""), Some("Name the session."));
        assert_eq!(name_problem("a b"), Some("Letters, digits, _ and - only."));
        assert_eq!(
            name_problem(&"x".repeat(51)),
            Some("At most 50 characters.")
        );
        assert_eq!(name_problem("claude-srv_2"), None);
    }

    /// A folder the node would refuse is said under Folder, not as a
    /// failed launch's red line that stays.
    #[test]
    fn a_folder_starts_at_the_root_or_at_home() {
        for fine in [
            "",
            "~",
            "~/src",
            "~\\work",
            "/srv",
            "C:\\src",
            "c:/x",
            "\\\\host\\share",
        ] {
            assert_eq!(folder_problem(fine), None, "{fine}");
        }
        for wrong in ["harbour", "src/x", "~x", "C:"] {
            assert!(folder_problem(wrong).is_some(), "{wrong}");
        }
    }

    #[test]
    fn the_preview_is_what_the_node_types() {
        assert_eq!(command_line("claude", " --x "), "claude --x");
        assert_eq!(command_line("", "--x"), "");
        assert_eq!(harness_label("claude-code"), "Claude Code");
        assert_eq!(harness_label("grok-build"), "Grok Build");
        assert_eq!(harness_label("agy"), "Antigravity");
    }

    #[test]
    fn notify_is_offered_for_the_harnesses_the_node_hooks() {
        assert!(notify_label("/usr/local/bin/claude").is_some());
        assert_eq!(
            notify_label(r"C:\tools\codex.exe"),
            notify_label("claude"),
            "the node reports a question of either"
        );
        assert_eq!(notify_label("aider"), None);
        assert_eq!(notify_label(""), None);
    }

    #[test]
    fn a_projects_row_ends_saying_it_is_paused_or_could_not_be_read() {
        use ahjo_terminals_contract::commands::ProjectStatus;
        let project = |path: &str, status, unreadable: Option<&str>| ProjectSummary {
            path: path.into(),
            name: String::new(),
            status,
            about: None,
            prefix: None,
            git: false,
            unreadable: unreadable.map(Into::into),
        };
        let projects = [
            project("/home/me/korpi", Some(ProjectStatus::Paused), None),
            project("/srv/broken", None, Some("database is locked")),
            project("/srv/kauri", None, None),
        ];
        let mut rows: Vec<Suggestion> = ["~/korpi/", "/srv/broken", "/srv/kauri", "/srv/other"]
            .map(|path| Suggestion {
                path: path.into(),
                ..Default::default()
            })
            .into();
        note_projects(&mut rows, &projects, Some("/home/me"));
        let notes: Vec<Option<&str>> = rows.iter().map(|r| r.note.as_deref()).collect();
        assert_eq!(
            notes,
            [
                Some("paused"),
                Some("unreadable: database is locked"),
                None,
                None
            ]
        );
    }

    #[test]
    fn a_launch_goes_where_it_was_pointed_while_that_node_is_known() {
        let known = |n: &str| n == "rig-win" || n == "rig-wsl";
        assert_eq!(
            launch_node(Some("rig-win"), Some("rig-wsl"), known).as_deref(),
            Some("rig-win")
        );
        assert_eq!(
            launch_node(Some("gone"), Some("rig-wsl"), known).as_deref(),
            Some("rig-wsl"),
            "a node the fleet no longer lists gives way to the serving one"
        );
        assert_eq!(
            launch_node(None, Some("rig-wsl"), known).as_deref(),
            Some("rig-wsl")
        );
        assert_eq!(launch_node(None, None, known), None);
    }

    // CHROTE's FolderField tests, on the rules under the Ahjo field.

    #[test]
    fn the_offered_folders_stand_until_something_is_typed() {
        assert_eq!(folder_list("/srv/chrote", false), FolderList::Offered);
        assert_eq!(folder_list("", true), FolderList::Offered);
        assert_eq!(folder_list("rep VSK", true), FolderList::Matching);
        assert_eq!(first_lit(&FolderList::Offered, 2), None);
    }

    #[test]
    fn a_fragment_ranks_the_offered_folders_with_the_best_lit() {
        let offered = [
            "/srv/chrote".to_string(),
            "/home/user/repos/VSK-Zone".to_string(),
            "/srv/context-citadel".to_string(),
        ];
        let found = matching("rep VSK", &offered);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, "/home/user/repos/VSK-Zone");
        assert_eq!(first_lit(&FolderList::Matching, found.len()), Some(0));
        let offered = ["/srv/music".to_string(), "/srv/chrote".to_string()];
        let paths: Vec<String> = matching("c", &offered)
            .into_iter()
            .map(|s| s.path)
            .collect();
        assert_eq!(
            paths,
            ["/srv/chrote", "/srv/music"],
            "a last part starting with the word comes first"
        );
    }

    #[test]
    fn fuzzy_folder_ranking_matches_chrote() {
        let paths = [
            "/srv/chroma-tester",
            "/srv/chrote",
            "/home/user/repos/VSK-Zone",
            "/home/user/repos/vsk-notes",
            "/VSK/elsewhere/project",
        ]
        .map(str::to_string);
        let names = |query| {
            matching(query, &paths)
                .into_iter()
                .map(|s| s.path)
                .collect::<Vec<_>>()
        };
        assert_eq!(names("chrote"), ["/srv/chrote", "/srv/chroma-tester"]);
        assert_eq!(
            names("rep VSK"),
            ["/home/user/repos/VSK-Zone", "/home/user/repos/vsk-notes"]
        );
        assert!(names("xyz").is_empty());
        let ties = [r"C:\repos\same", r"D:\repos\same"].map(str::to_string);
        assert_eq!(
            matching("same", &ties)
                .into_iter()
                .map(|s| s.path)
                .collect::<Vec<_>>(),
            ties
        );
    }

    /// ahjo-7rc: a fragment finds a project nobody launched in yet.
    #[test]
    fn a_fragment_finds_the_nodes_projects_after_the_offered_folders() {
        let offered = [
            "/srv/ahjo".to_string(),
            "~".to_string(),
            "/home/user/wealth/".to_string(),
        ];
        let projects = [
            "/home/user/wealth".to_string(),
            "/srv/games/korpi".to_string(),
            "/srv/ahjo".to_string(),
        ];
        let all = searched(&offered, &projects, None);
        assert_eq!(
            all,
            ["/srv/ahjo", "~", "/home/user/wealth/", "/srv/games/korpi"],
            "a folder Tab completed is the project it names"
        );
        let first = |q| matching(q, &all).into_iter().next().map(|s| s.path);
        assert_eq!(first("wealth").as_deref(), Some("/home/user/wealth/"));
        assert_eq!(first("kor").as_deref(), Some("/srv/games/korpi"));
        assert_eq!(first("KOR").as_deref(), Some("/srv/games/korpi"));
    }

    #[test]
    fn a_suggestion_marks_the_letters_that_found_it_in_its_path() {
        let offered = [
            "/home/user/repos/VSK-Zone".to_string(),
            r"C:\repos\same".to_string(),
        ];
        let marked = |q| -> Vec<String> {
            let found = matching(q, &offered);
            let s = &found[0];
            let chars: Vec<char> = s.path.chars().collect();
            s.at.iter().map(|&i| chars[i].to_string()).collect()
        };
        assert_eq!(marked("rep VSK"), ["r", "e", "p", "V", "S", "K"]);
        assert_eq!(marked("rpsm"), ["r", "p", "s", "m"]);
        let found = matching("rep VSK", &offered);
        assert_eq!(found[0].at, vec![11, 12, 13, 17, 18, 19]);
        // Listed inside a folder, the start that was typed.
        let inside = inside("/srv/", "ch", &["chrote".to_string()]);
        assert_eq!(inside[0].at, vec![5, 6]);
    }

    /// A project under the home folder is found once, however the launcher
    /// and the node's walk each wrote it.
    #[test]
    fn a_folder_under_home_is_one_folder_written_with_a_tilde() {
        let home = Some("/home/user");
        assert_eq!(tilde("/home/user", home), "~");
        assert_eq!(tilde("/home/user/", Some("/home/user/")), "~/");
        assert_eq!(tilde("/home/user/wealth", home), "~/wealth");
        assert_eq!(tilde("/home/users/x", home), "/home/users/x");
        assert_eq!(tilde(r"C:\Users\me\src", Some(r"C:\Users\me")), r"~\src");
        assert_eq!(tilde("/srv/ahjo", None), "/srv/ahjo");
        let offered = ["~/wealth".to_string()];
        let projects = [
            "/home/user/wealth".to_string(),
            "/home/user/korpi".to_string(),
        ];
        assert_eq!(searched(&offered, &projects, home), ["~/wealth", "~/korpi"]);
        let at = |cwd: &str| Session {
            cwd: Some(cwd.into()),
            ..Default::default()
        };
        assert_eq!(
            folders(
                &["/home/user/wealth".into()],
                &["~".into(), "~/wealth".into()],
                &[at("/home/user"), at("/home/user/korpi")],
                "",
                home
            ),
            ["~/wealth", "~", "~/korpi"]
        );
    }

    #[test]
    fn a_typed_path_lists_the_folders_under_it_dot_folders_last() {
        let list = folder_list("/home/user/re", true);
        assert_eq!(
            list,
            FolderList::Inside {
                dir: "/home/user/".into(),
                segment: "re".into()
            }
        );
        let names = [".cache", "research", "repos"].map(String::from);
        let all: Vec<String> = inside("/home/user/", "", &names)
            .into_iter()
            .map(|s| s.path)
            .collect();
        assert_eq!(
            all,
            [
                "/home/user/research",
                "/home/user/repos",
                "/home/user/.cache"
            ]
        );
        let some = inside("/home/user/", "RE", &names);
        assert_eq!(some.len(), 2);
        assert_eq!(
            first_lit(&list, some.len()),
            None,
            "Enter means the typed path"
        );
        let lit = step(step(None, 2, true, &list), 2, true, &list);
        assert_eq!(lit, Some(1));
        assert_eq!(
            some[1].complete, "/home/user/repos/",
            "Tab lists inside next"
        );
        assert_eq!(step(Some(0), 2, false, &list), None);
        assert_eq!(step(Some(0), 2, false, &FolderList::Matching), Some(0));
    }

    #[test]
    fn a_windows_path_completes_with_its_own_separator() {
        assert_eq!(
            folder_list(r"C:\Users\me\sr", true),
            FolderList::Inside {
                dir: r"C:\Users\me\".into(),
                segment: "sr".into()
            }
        );
        let s = inside(r"C:\Users\me\", "sr", &["src".to_string()]);
        assert_eq!(s[0].complete, r"C:\Users\me\src\");
        assert_eq!(
            folder_list("~/wo", true),
            FolderList::Inside {
                dir: "~/".into(),
                segment: "wo".into()
            },
            "the node lists under its home"
        );
        assert_eq!(folder_list("~", true), FolderList::Matching);
    }

    #[test]
    fn folders_are_the_nodes_then_the_users_live_sessions_newest_first() {
        let at = |cwd: &str, user: Option<&str>, last: u64| Session {
            cwd: Some(cwd.into()),
            user: user.map(Into::into),
            last: Some(last),
            ..Default::default()
        };
        let live = [
            at("/srv/a", None, 1),
            at("/srv/b", None, 3),
            at("~", None, 2),
            at("/home/alice", Some("alice"), 9),
        ];
        assert_eq!(
            folders(&[], &["~".into()], &live, "", None),
            ["~", "/srv/b", "/srv/a"]
        );
        assert_eq!(folders(&[], &[], &live, "alice", None), ["/home/alice"]);
        // Where this device launched last comes first, so it is where the
        // next launch goes, then the rest in the order they were used.
        let launched = ["/srv/a".to_string(), "/tmp/proj".to_string()];
        assert_eq!(
            folders(&launched, &["~".into()], &live, "", None),
            ["/srv/a", "/tmp/proj", "~", "/srv/b"]
        );
    }

    #[test]
    fn typing_leads_to_the_folder_named_or_the_only_one_left() {
        let folders = ["srv".to_string(), "srv-old".into(), "home".into()];
        assert_eq!(leads_to("/", "srv", &folders).as_deref(), Some("/srv/"));
        assert_eq!(leads_to("/", "h", &folders).as_deref(), Some("/home/"));
        assert_eq!(leads_to("/", "s", &folders), None);
        assert_eq!(leads_to("/", "", &folders), None);
        assert_eq!(
            leads_to("C:\\", "Srv", &folders).as_deref(),
            Some("C:\\srv\\")
        );
    }

    /// ahjo-6h05: only whole words and their Enter reach the agent.
    #[test]
    fn words_held_for_a_launch_are_edited_as_on_a_line() {
        let typed = |keys: &[&[u8]]| {
            let mut text = String::new();
            keys.iter().for_each(|k| type_into(&mut text, k));
            text
        };
        assert_eq!(typed(&[b"\r", b"h", b"o", b"\x7f", b"i", b"\r"]), "hi\r");
        assert_eq!(typed(&[b"a", b"\x1b\r", b"b", b"\n"]), "a\nb\n");
        assert_eq!(typed(&[b"1\r\n2\r3\n"]), "1\n2\n3\n");
        assert_eq!(typed(&[b"a", b"\x1b[D", b"\x1b", b"b"]), "ab");
        assert_eq!(typed(&["yö two ".as_bytes(), b"\x17"]), "yö ");
        assert_eq!(typed(&["a\u{3000}b".as_bytes(), b"\x17"]), "a\u{3000}");
        assert_eq!(typed(&[b"\t", b"\tpasted"]), "\tpasted");
        assert_eq!(typed(&[b"one", b"\x08", b"\r"]), "");
        assert_eq!(typed(&[b"one", b"\r", b"two", b"\x03", b"x"]), "x");
    }

    #[test]
    fn held_pastes_keep_their_controls_out_of_keys() {
        for shell in [true, false] {
            let mut held = HeldKeys::new(shell);
            held.hold(b"a", !shell);
            held.paste("\x03", !shell);
            held.hold(b"b", !shell);
            assert_eq!(
                held.rest,
                [
                    HeldInput::Keys(vec![b'a']),
                    HeldInput::Paste("\x03".into()),
                    HeldInput::Keys(vec![b'b']),
                ]
            );
        }
        let mut agent = HeldKeys::new(false);
        agent.hold(b"a", false);
        agent.hold(b"\r", false);
        agent.paste("\x03", false);
        assert_eq!(agent.send(), Some(("a".into(), true)));
        assert_eq!(agent.rest, [HeldInput::Paste("\x03".into())]);
    }

    /// ahjo-6h05: what goes to the agent, and what follows it as keys.
    #[test]
    fn held_keys_are_sent_as_words_and_the_line_after_them() {
        let held = |shell: bool, keys: &[&[u8]]| {
            let mut held = HeldKeys::new(shell);
            keys.iter().for_each(|k| assert!(!held.hold(k, false)));
            held
        };
        assert_eq!(held(false, &[b"\r"]).send(), None);
        assert_eq!(held(false, &[b"a"]).send(), Some(("a".into(), false)));
        let mut agent = held(false, &[b"a", b"\r", b"b", b"\r", b"c"]);
        assert_eq!(agent.send(), Some(("a\nb".into(), true)));
        assert_eq!(agent.rest, [HeldInput::Keys(b"c".to_vec())]);
        // A line break that is no Enter sends nothing by itself.
        let mut half = held(false, &[b"a", b"\x1b\r", b"b"]);
        assert_eq!(half.send(), Some(("a\nb".into(), false)));
        let mut two = held(false, &[b"a", b"\n", b"b", b"\r", b"c", b"\n", b"d"]);
        assert_eq!(two.send(), Some(("a\nb".into(), true)));
        assert_eq!(two.rest, [HeldInput::Keys(b"c\nd".to_vec())]);
        assert!(!agent.hold(b"\t", true));
        assert_eq!(agent.rest, [HeldInput::Keys(b"c\t".to_vec())]);
        assert!(agent.hold(b"\x03", true), "the node hears it");
        assert!(agent.rest.is_empty(), "the line it takes back is not typed");
        let shell = held(true, &[b"\r", b"a", b"\t", b"\x1b[D", b"\r"]);
        assert_eq!(shell.rest, [HeldInput::Keys(b"a\t\x1b[D\r".to_vec())]);
    }

    #[test]
    fn the_next_harness_goes_round_and_a_lone_one_stays() {
        let all = [
            "shell".to_string(),
            "claude".to_string(),
            "codex".to_string(),
        ];
        assert_eq!(neighbour(&all, "shell", true).as_deref(), Some("claude"));
        assert_eq!(neighbour(&all, "codex", true).as_deref(), Some("shell"));
        assert_eq!(neighbour(&all, "shell", false).as_deref(), Some("codex"));
        assert_eq!(neighbour(&all[..1], "shell", true), None);
        assert_eq!(neighbour(&all, "gone", true), None);
    }
}
