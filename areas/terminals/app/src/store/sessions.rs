//! Finding and describing sessions: the rail's groups and search, the marks
//! a row carries, and Send's ranking. Pure, so it is tested on its own.

use ahjo_app_kit::text::fuzzy;
use ahjo_terminals_contract::{AgentEvent, EventKind, Session};
use serde::{Deserialize, Serialize};

/// A session as it was listed, to know it by when its name is another's:
/// the one a match's pane was seen in, or one an offer or a kill is about.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeldBy {
    /// tmux's id.
    pub id: String,
    /// Its name as last listed.
    pub name: String,
    pub(crate) created: Option<i64>,
}

impl HeldBy {
    pub fn of(s: &Session) -> Self {
        Self {
            id: s.id.clone(),
            name: s.name.clone(),
            created: s.created,
        }
    }

    /// One a launch started, before the node lists it.
    pub fn started(id: String, name: String) -> Self {
        Self {
            id,
            name,
            created: None,
        }
    }

    /// Whether `other`, held at another time, is that session too, as far as
    /// is known.
    pub fn may_be(&self, other: &HeldBy) -> bool {
        self.told(&other.id, other.created) != Some(false)
    }

    /// Whether `s` is that session, and not one with its number from a tmux
    /// started again. `None` while the node has not said when `s` was made.
    pub fn is(&self, s: &Session) -> Option<bool> {
        self.told(&s.id, s.created)
    }

    /// Whether it was held before the node said when it was made, and `s` has
    /// a time: `s` may then be another, from a tmux started again since.
    pub fn is_older_than_its_time(&self, s: &Session) -> bool {
        self.created.is_none() && s.created.is_some()
    }

    fn told(&self, id: &str, created: Option<i64>) -> Option<bool> {
        if self.id != id {
            return Some(false);
        }
        match (self.created, created) {
            (Some(_), None) => None,
            (Some(then), Some(now)) => Some(then == now),
            (None, _) => Some(true),
        }
    }
}

/// Why a session held earlier is not acted on now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lost {
    Gone,
    /// One has its number, and its node has not said when it was made: after
    /// a restart of tmux it may be another.
    Unsure,
}

impl Lost {
    pub fn words(self) -> &'static str {
        match self {
            Lost::Gone => "it is gone",
            Lost::Unsure => "its device has not said yet that it is the same session",
        }
    }
}

/// Which node and session, across tmux restarts: tmux's ids start over when
/// its server does, names don't. `user` is whose server, "" for the service
/// user's own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Key {
    #[serde(default)]
    pub node: String,
    #[serde(default)]
    pub user: String,
    pub name: String,
}

impl Key {
    pub fn of(s: &Session) -> Self {
        Key {
            node: s.node.clone(),
            user: s.user.clone().unwrap_or_default(),
            name: s.name.clone(),
        }
    }

    /// One string for sets and storage: node ids, tmux names and Unix user
    /// names cannot hold a `:`.
    pub fn text(&self) -> String {
        format!("{}:{}:{}", self.node, self.user, self.name)
    }
}

pub fn is(s: &Session, k: &Key) -> bool {
    s.node == k.node && s.name == k.name && s.user.as_deref().unwrap_or("") == k.user
}

pub fn find<'a>(sessions: &'a [Session], k: &Key) -> Option<&'a Session> {
    sessions.iter().find(|s| is(s, k))
}

/// Sessions of one project, as the list shows them together.
#[derive(Debug, PartialEq)]
pub struct Group<'a> {
    /// What says it is the same group: the project's folder, or [`OTHER`].
    pub key: &'a str,
    pub name: &'a str,
    pub members: Vec<&'a Session>,
}

impl Group<'_> {
    /// What the settings keep while the group is folded: its own on each
    /// node, where one folder can hold another project.
    pub fn fold_key(&self, node: &str) -> String {
        format!("{node}::{}", self.key)
    }
}

/// What the settings keep while a whole node is folded; no group's key,
/// since a group has a folder or [`OTHER`].
pub fn node_fold_key(node: &str) -> String {
    format!("{node}::")
}

/// The group of sessions started in no project's folder.
pub const OTHER: &str = "Other";

/// Names in natural order: a run of digits compares as its number, so
/// `agent-2` comes before `agent-10`; letters compare case aside, then as
/// written.
pub fn natural(a: &str, b: &str) -> std::cmp::Ordering {
    fn parts(s: &str) -> Vec<(bool, &str)> {
        let mut out = vec![];
        let mut start = 0;
        let bytes = s.as_bytes();
        for i in 1..=bytes.len() {
            if i == bytes.len() || bytes[i].is_ascii_digit() != bytes[start].is_ascii_digit() {
                out.push((bytes[start].is_ascii_digit(), &s[start..i]));
                start = i;
            }
        }
        out
    }
    let key = |s: &str| {
        parts(s)
            .into_iter()
            .map(|(digits, p)| match digits {
                true => (
                    0u8,
                    p.trim_start_matches('0').len(),
                    p.trim_start_matches('0').to_string(),
                ),
                false => (1u8, 0, p.to_lowercase()),
            })
            .collect::<Vec<_>>()
    };
    key(a).cmp(&key(b)).then_with(|| a.cmp(b))
}

/// Sessions by the project they were started in: projects by name, then
/// [`OTHER`]; within a group by name, both in natural order.
pub fn groups<'a>(shown: &[&'a Session]) -> Vec<Group<'a>> {
    let mut list = shown.to_vec();
    list.sort_by(|a, b| natural(&a.name, &b.name).then_with(|| a.user.cmp(&b.user)));
    let mut out: Vec<Group<'a>> = Vec::new();
    for s in list {
        let (key, name) = match &s.project {
            Some(project) => (project.folder.as_str(), project.name.as_str()),
            None => (OTHER, OTHER),
        };
        match out.iter_mut().find(|g| g.key == key) {
            Some(group) => group.members.push(s),
            None => out.push(Group {
                key,
                name,
                members: vec![s],
            }),
        }
    }
    out.sort_by(|a, b| {
        (a.key == OTHER)
            .cmp(&(b.key == OTHER))
            .then_with(|| natural(a.name, b.name))
            .then_with(|| a.key.cmp(b.key))
    });
    out
}

/// Sessions found by the words typed, forgivingly ([`fuzzy`]): by name,
/// else by the program they run, their folder or their project; best first, names that
/// start with what was typed before the rest.
pub fn search<'a>(sessions: &'a [Session], query: &str) -> Vec<&'a Session> {
    if query.trim().is_empty() {
        return sessions.iter().collect();
    }
    let mut found: Vec<(i64, usize, &Session)> = sessions
        .iter()
        .enumerate()
        .filter_map(|(i, s)| fuzzy::find_fields(query, &fields(s)).map(|h| (h.score, i, s)))
        .collect();
    found.sort_by_key(|(score, i, _)| (std::cmp::Reverse(*score), *i));
    found.into_iter().map(|(_, _, s)| s).collect()
}

/// What [`search`] finds a session by: its name, its program, its folder,
/// its project.
fn fields(s: &Session) -> [&str; 4] {
    let program = s.command.as_deref().map(program).unwrap_or("");
    let project = s.project.as_ref().map_or("", |p| p.name.as_str());
    [s.name.as_str(), program, folder(s), project]
}

/// The letters of the session's name (character indices) that the words
/// typed found it by, as [`search`] reads them; none where only another
/// of its fields has them.
pub fn found_in_name(s: &Session, query: &str) -> Vec<usize> {
    fuzzy::find_each_field(query, &fields(s))
        .and_then(|h| h.at.into_iter().next())
        .unwrap_or_default()
}

/// The last name of the session's folder, "" if it reports none.
pub fn folder(s: &Session) -> &str {
    s.cwd
        .as_deref()
        .and_then(|c| c.rsplit(['/', '\\']).find(|x| !x.is_empty()))
        .unwrap_or("")
}

pub struct Badge {
    /// CHROTE's one-glyph marker, for the rail row.
    pub mark: &'static str,
    pub text: String,
    pub why: String,
}

/// Shells tmux names as a pane's command: a row shows no mark for them.
const SHELLS: [&str; 6] = ["sh", "bash", "dash", "fish", "ksh", "zsh"];

/// What a row shows for the program a session runs, as CHROTE does: a
/// harness mark for `claude` and `codex`, nothing for a shell, else the
/// command's own name.
#[derive(Debug, PartialEq, Eq)]
pub enum Running<'a> {
    Harness(&'static str),
    Command(&'a str),
    Nothing,
}

pub fn running(s: &Session) -> Running<'_> {
    classify(s.command.as_deref().map(program))
}

/// The pane being pointed at need not be the session's active pane.
pub fn pane_is_harness(session: &Session, pane: u32) -> bool {
    pane_harness(session, pane).is_some()
}

/// The id of the harness that runs in a pane.
pub fn pane_harness(session: &Session, pane: u32) -> Option<&'static str> {
    match classify(pane_program(session, pane)) {
        Running::Harness(id) => Some(id),
        Running::Command(_) | Running::Nothing => None,
    }
}

fn classify(command: Option<&str>) -> Running<'_> {
    match command {
        None | Some("") => Running::Nothing,
        Some(c) if is_shell(c) || c == "systemd-run" => Running::Nothing,
        Some("claude") => Running::Harness("claude-code"),
        Some("codex") => Running::Harness("codex"),
        Some("grok") => Running::Harness("grok"),
        Some("agy") => Running::Harness("agy"),
        Some("freehand") => Running::Harness("freehand"),
        Some("pi") => Running::Harness("pi"),
        Some(c) => Running::Command(c),
    }
}

/// The foreground program in a particular pane. Older nodes report only
/// the session's active pane, which is unambiguous for a one-pane session.
pub fn pane_program(session: &Session, pane: u32) -> Option<&str> {
    let shown = session.panes.iter().find(|p| p.id == pane)?;
    shown
        .command
        .as_deref()
        .or_else(|| {
            (session.panes.len() == 1)
                .then_some(session.command.as_deref())
                .flatten()
        })
        .map(program)
}

/// An agent runs in it: a known harness, or one that reports through its
/// hooks. A shell or another program is not one.
pub fn is_agent(s: &Session) -> bool {
    matches!(running(s), Running::Harness(_)) || s.event.is_some()
}

/// A shell, the resting state: a Unix shell, or a Windows node's.
pub fn is_shell(program: &str) -> bool {
    SHELLS.contains(&program) || ["pwsh", "powershell", "cmd"].contains(&program)
}

/// A command's program name: a Windows node reports `powershell.exe` or a
/// whole path, which is `powershell` here.
pub fn program(command: &str) -> &str {
    let name = command.trim().rsplit(['/', '\\']).next().unwrap_or("");
    match name.len().checked_sub(4) {
        Some(i)
            if name
                .get(i..)
                .is_some_and(|x| x.eq_ignore_ascii_case(".exe")) =>
        {
            &name[..i]
        }
        _ => name,
    }
}

/// What makes a session not what one terminal shows (ADR-0017 decision 7),
/// and nothing else: the set must not grow into decoration. The user is
/// drawn as its square, not here.
pub fn badges(s: &Session) -> Vec<Badge> {
    let mut list = Vec::new();
    let mut add =
        |mark: &'static str, text: String, why: String| list.push(Badge { mark, text, why });
    let panes = s.panes.len();
    if panes > 1 {
        add(
            "⊞",
            format!("{panes} panes"),
            format!("{panes} panes; a terminal shows one at a time."),
        );
    }
    let windows = s.windows.unwrap_or(1);
    if windows > 1 {
        add(
            "⊞",
            format!("{windows} windows"),
            format!("{windows} tmux windows; Ahjo shows the current one."),
        );
    }
    let foreign = s.foreign.unwrap_or(0);
    if foreign > 0 {
        let text = if foreign == 1 {
            "attached".to_string()
        } else {
            format!("{foreign} attached")
        };
        let clients = if foreign == 1 { "client" } else { "clients" };
        add(
            "◈",
            text,
            format!("{foreign} other {clients} attached, such as an SSH session."),
        );
    }
    if s.pinned == Some(true) {
        add(
            "⊡",
            "pinned".into(),
            "window-size is manual: the window keeps its size whoever views it.".into(),
        );
    }
    list
}

/// How many of a node's sessions report tmux's mouse on, of those that
/// report it at all.
pub fn mouse_on(sessions: &[Session]) -> (usize, usize) {
    let told: Vec<bool> = sessions.iter().filter_map(|s| s.mouse).collect();
    (told.iter().filter(|on| **on).count(), told.len())
}

/// What the session's screens ask: the first waiting pane's question, ""
/// if it isn't on screen, or `None` if nothing waits.
pub fn waiting(s: &Session) -> Option<&str> {
    s.panes.iter().find_map(|p| p.waiting.as_deref())
}

/// The sessions in `after` that wait and didn't in `before`.
pub fn started_waiting<'a>(before: &[Session], after: &'a [Session]) -> Vec<&'a Session> {
    let was: std::collections::HashSet<String> = before
        .iter()
        .filter(|s| waiting(s).is_some())
        .map(|s| Key::of(s).text())
        .collect();
    after
        .iter()
        .filter(|s| waiting(s).is_some() && !was.contains(&Key::of(s).text()))
        .collect()
}

/// The session's agent event while it is news: nobody has looked since.
pub fn news(s: &Session) -> Option<&AgentEvent> {
    s.event.as_ref().filter(|e| !e.seen)
}

/// Whether the session asks the user something now: a question on its
/// screen, or a needs-input report not yet looked at. A finished report
/// before it is old news.
pub fn asks(s: &Session) -> bool {
    waiting(s).is_some() || news(s).is_some_and(|e| e.kind == EventKind::NeedsInput)
}

/// Where Ctrl+Shift+Space goes: a session with a question on its screen, then one
/// whose agent reported it needs input, the latest first, then the one
/// whose agent reported last and has not been looked at. Never the session
/// the user is on, `here`.
pub fn next_news<'a>(all: &'a [Session], here: Option<&Key>) -> Option<&'a Session> {
    let elsewhere = |s: &&Session| here.is_none_or(|k| *k != Key::of(s));
    let latest = |s: &&Session| news(s).map_or(0, |e| e.at);
    all.iter()
        .filter(elsewhere)
        .filter(|s| waiting(s).is_some())
        .max_by_key(latest)
        .or_else(|| {
            all.iter()
                .filter(elsewhere)
                .filter(|s| asks(s))
                .max_by_key(latest)
        })
        .or_else(|| {
            all.iter()
                .filter(elsewhere)
                .filter(|s| news(s).is_some())
                .max_by_key(latest)
        })
}

/// The sessions in `after` whose agent reported since `before`: an unseen
/// event `before` didn't have for that session.
pub fn reported<'a>(before: &[Session], after: &'a [Session]) -> Vec<&'a Session> {
    after
        .iter()
        .filter(|s| {
            news(s).is_some_and(|e| {
                find(before, &Key::of(s))
                    .and_then(|b| b.event.as_ref())
                    .is_none_or(|was| was.at != e.at)
            })
        })
        .collect()
}

/// What a report says, `build finished` or `build needs input`.
pub fn report_title(s: &Session, e: &AgentEvent) -> String {
    match e.kind {
        EventKind::Finished => format!("{} finished", s.name),
        EventKind::NeedsInput => format!("{} needs input", s.name),
    }
}

/// How long ago, compact: `40s`, `5m`, `3h`, `2d`.
pub fn ago(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        _ => format!("{}d", s / 86400),
    }
}

/// Whose tmux server a session is on, as a sentence names it.
pub fn server_of(s: &Session) -> String {
    match &s.user {
        Some(user) => format!("{user}'s tmux server"),
        None => "the node's tmux server".to_string(),
    }
}

/// The servers of `sessions` that do not answer, each once: in few words,
/// the name first as a narrow list cuts the end, and in a sentence.
pub fn silent_servers(sessions: &[Session]) -> Option<(String, String)> {
    let silent: std::collections::BTreeMap<String, &str> = (sessions.iter())
        .filter(|s| s.silent)
        .map(|s| (server_of(s), s.user.as_deref().unwrap_or("tmux")))
        .collect();
    let short: Vec<&str> = silent.values().copied().collect();
    let whole: Vec<&str> = silent.keys().map(String::as_str).collect();
    (!silent.is_empty()).then(|| {
        (
            format!("{}: no answer", short.join(", ")),
            format!("No answer from {}", whole.join(", ")),
        )
    })
}

/// A row's activity: `active` while it writes, then how long since;
/// `no answer` while its server gives none.
pub fn activity(s: &Session, now_ms: u64) -> String {
    if s.silent {
        return "no answer".into();
    }
    if s.active == Some(true) {
        return "active".into();
    }
    s.last
        .map(|l| ago(now_ms.saturating_sub(l)))
        .unwrap_or_default()
}

/// Send's targets: with nothing typed, recent targets first (most recent
/// first), then the rest in the list's order; with a query, the search.
pub fn targets<'a>(sessions: &'a [Session], recent: &[String]) -> Vec<&'a Session> {
    let rank = |s: &Session| {
        recent
            .iter()
            .position(|r| *r == Key::of(s).text())
            .unwrap_or(recent.len())
    };
    // Then by name, as the rail reads, not in the order nodes listed them.
    let mut list: Vec<&Session> = sessions.iter().collect();
    list.sort_by(|a, b| (rank(a), &a.name, &a.node).cmp(&(rank(b), &b.name, &b.node)));
    list
}

/// `recent` with `id` moved to the front, at most `limit` long.
pub fn remember(recent: &mut Vec<String>, id: &str, limit: usize) {
    recent.retain(|r| r != id);
    recent.insert(0, id.to_string());
    recent.truncate(limit);
}

/// The last `n` lines of a screen's text that hold something: a screen
/// whose output sits at the top shows it, not its empty rows.
pub fn screen_tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let end = lines
        .iter()
        .rposition(|l| !l.trim().is_empty())
        .map_or(0, |i| i + 1);
    lines[end.saturating_sub(n)..end].join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_terminals_contract::Pane;

    fn s(name: &str) -> Session {
        Session {
            node: "n".into(),
            name: name.into(),
            panes: vec![Pane {
                id: 1,
                cols: 80,
                rows: 24,
                waiting: None,
                command: None,
            }],
            ..Default::default()
        }
    }

    #[test]
    fn a_silent_servers_sessions_say_so_and_name_it_once() {
        let on = |name: &str, user: Option<&str>, silent| Session {
            user: user.map(str::to_owned),
            silent,
            active: Some(true),
            ..s(name)
        };
        let all = [
            on("a", Some("alice"), true),
            on("b", Some("alice"), true),
            on("c", None, false),
        ];
        let said = |short: &str, whole: &str| Some((short.to_string(), whole.to_string()));
        assert_eq!(
            silent_servers(&all),
            said("alice: no answer", "No answer from alice's tmux server")
        );
        assert_eq!(
            silent_servers(&[on("c", None, true)]),
            said("tmux: no answer", "No answer from the node's tmux server")
        );
        assert_eq!(silent_servers(&all[2..]), None);
        assert_eq!(activity(&all[0], 0), "no answer");
        assert_eq!(activity(&all[2], 0), "active");
        assert_eq!(server_of(&all[2]), "the node's tmux server");
    }

    /// One offered before its time was known is still that session for Edit
    /// name, and Kill can tell that it was (ahjo-lcbo).
    #[test]
    fn a_session_held_before_its_time_is_known_by_its_id() {
        let mut s = Session {
            id: "$1".into(),
            ..Session::default()
        };
        let held = HeldBy::of(&s);
        assert!(!held.is_older_than_its_time(&s));
        s.created = Some(7);
        assert_eq!(held.is(&s), Some(true));
        assert!(held.is_older_than_its_time(&s));
        assert!(!HeldBy::of(&s).is_older_than_its_time(&s));
    }

    #[test]
    fn counts_the_sessions_that_report_the_mouse_on() {
        let with = |mouse| Session { mouse, ..s("x") };
        assert_eq!(mouse_on(&[]), (0, 0));
        assert_eq!(
            mouse_on(&[with(Some(true)), with(None), with(Some(false))]),
            (1, 2)
        );
    }

    #[test]
    fn sessions_group_by_the_project_they_were_started_in() {
        let at = |name: &str, folder: &str, project: &str| Session {
            project: Some(ahjo_terminals_contract::SessionProject {
                folder: folder.into(),
                name: project.into(),
            }),
            ..s(name)
        };
        let list = [
            s("ahjo-notes"),
            at("toolbar", "/srv/ahjo", "Ahjo"),
            at("review-10", "/srv/ahjo", "Ahjo"),
            at("search", "/srv/brain", "brain"),
            at("ahjo-copy", "/old/ahjo", "Ahjo"),
            at("review-9", "/srv/ahjo", "Ahjo"),
        ];
        let shown = |list: &[&Session]| -> Vec<(String, String, Vec<String>)> {
            (groups(list).iter())
                .map(|g| {
                    let members = g.members.iter().map(|s| s.name.clone()).collect();
                    (g.key.into(), g.name.into(), members)
                })
                .collect()
        };
        let group = |key: &str, name: &str, members: &[&str]| {
            let members = members.iter().map(|m| m.to_string()).collect();
            (key.to_string(), name.to_string(), members)
        };
        assert_eq!(
            shown(&list.iter().collect::<Vec<_>>()),
            [
                // Two projects of one name stay two.
                group("/old/ahjo", "Ahjo", &["ahjo-copy"]),
                group("/srv/ahjo", "Ahjo", &["review-9", "review-10", "toolbar"]),
                group("/srv/brain", "brain", &["search"]),
                group(OTHER, OTHER, &["ahjo-notes"]),
            ]
        );
        assert_eq!(
            shown(&search(&list, "brain")),
            [group("/srv/brain", "brain", &["search"])],
            "a search finds a project's sessions"
        );
        let other = groups(&[&list[0]]).remove(0);
        assert_ne!(other.fold_key("one"), other.fold_key("two"));
    }

    #[test]
    fn names_sort_naturally() {
        let mut names = [
            "agent-10",
            "agent-2",
            "Agent-3",
            "agent-02b",
            "agent",
            "agent-1",
        ];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(
            names,
            [
                "agent",
                "agent-1",
                "agent-2",
                "agent-02b",
                "Agent-3",
                "agent-10"
            ]
        );
    }

    #[test]
    fn search_puts_prefix_matches_first() {
        let list = [s("my-build"), s("build-log"), s("clock")];
        let found: Vec<&str> = search(&list, "BUILD")
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(found, ["build-log", "my-build"]);
        assert_eq!(search(&list, "  ").len(), 3);
    }

    /// A slip, letters apart or the program it runs still find a session,
    /// best first.
    #[test]
    fn search_forgives_and_reads_the_program_and_folder() {
        let mut list = [s("db-migrate"), s("docs-writer"), s("harbour-ops")];
        list[1].command = Some("claude".into());
        list[2].cwd = Some("/home/x/harbour".into());
        let names =
            |q: &str| -> Vec<String> { search(&list, q).iter().map(|s| s.name.clone()).collect() };
        assert_eq!(names("dbm"), ["db-migrate"]);
        assert_eq!(names("mirgate"), ["db-migrate"]);
        assert_eq!(names("claude"), ["docs-writer"]);
        assert_eq!(names("harbuor"), ["harbour-ops"]);
        assert!(names("zebra").is_empty());
    }

    #[test]
    fn badges_only_say_what_one_terminal_does_not_show() {
        let mut x = s("a");
        assert!(badges(&x).is_empty());
        x.foreign = Some(1);
        x.mouse = Some(false);
        x.windows = Some(2);
        let b: Vec<String> = badges(&x).into_iter().map(|b| b.text).collect();
        assert_eq!(
            b,
            ["2 windows", "attached"],
            "tmux's mouse is other clients' concern"
        );
    }

    #[test]
    fn a_row_marks_a_harness_names_a_program_and_leaves_a_shell_bare() {
        let mut x = s("a");
        assert_eq!(running(&x), Running::Nothing);
        for (command, shown) in [
            ("claude", Running::Harness("claude-code")),
            ("codex", Running::Harness("codex")),
            ("grok", Running::Harness("grok")),
            ("agy", Running::Harness("agy")),
            ("pi", Running::Harness("pi")),
            ("bash", Running::Nothing),
            ("systemd-run", Running::Nothing),
            ("/usr/bin/systemd-run", Running::Nothing),
            ("sleep", Running::Command("sleep")),
            ("powershell.exe", Running::Nothing),
            (r"C:\Tools\htop.EXE", Running::Command("htop")),
        ] {
            x.command = Some(command.into());
            assert_eq!(running(&x), shown);
        }
    }

    #[test]
    fn waiting_is_noticed_once() {
        let before = [s("a"), s("b")];
        let mut after = before.clone();
        after[1].panes[0].waiting = Some("Proceed?".into());
        let started: Vec<&str> = started_waiting(&before, &after)
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(started, ["b"]);
        assert!(started_waiting(&after, &after).is_empty());
    }

    #[test]
    fn a_report_is_told_once_and_not_once_seen() {
        let event = |at, seen| {
            Some(AgentEvent {
                kind: EventKind::Finished,
                at,
                seen,
                summary: String::new(),
            })
        };
        let before = [s("a"), s("b")];
        let mut after = before.clone();
        after[0].event = event(5, false);
        after[1].event = event(6, true);
        let told: Vec<&str> = reported(&before, &after)
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(told, ["a"], "a seen report is not news");
        assert!(reported(&after, &after).is_empty(), "told once");
        let mut again = after.clone();
        again[0].event = event(9, false);
        assert_eq!(reported(&after, &again).len(), 1, "a new report is news");
        assert_eq!(
            report_title(&again[0], again[0].event.as_ref().unwrap()),
            "a finished"
        );
        assert_eq!(next_news(&again, None).unwrap().name, "a", "b's is seen");
        again[1].event = event(12, false);
        assert_eq!(next_news(&again, None).unwrap().name, "b", "the latest");
        assert!(next_news(&before, None).is_none());

        // A session that asks comes before any report, newer or not, and
        // the one the user is on is passed over.
        let mut asking = again.to_vec();
        asking.push(s("c"));
        asking[2].panes[0].waiting = Some("Tea or coffee?".into());
        assert_eq!(next_news(&asking, None).unwrap().name, "c");
        let here = Key::of(&asking[2]);
        assert_eq!(next_news(&asking, Some(&here)).unwrap().name, "b");
        asking[2].panes[0].waiting = None;
        asking[0].event = Some(AgentEvent {
            kind: EventKind::NeedsInput,
            at: 1,
            seen: false,
            summary: String::new(),
        });
        assert_eq!(next_news(&asking, None).unwrap().name, "a", "it asked");

        // A question on screen beats a newer needs-input report.
        asking[0].event.as_mut().unwrap().at = 99;
        asking[2].panes[0].waiting = Some("Tea or coffee?".into());
        assert_eq!(
            next_news(&asking, None).unwrap().name,
            "c",
            "questions first"
        );
    }

    #[test]
    fn send_ranks_recent_first_and_remembers_five() {
        let list = [s("b"), s("c"), s("a")];
        let recent = vec![Key::of(&list[1]).text()];
        let t: Vec<&str> = targets(&list, &recent)
            .iter()
            .map(|s| s.name.as_str())
            .collect();
        assert_eq!(t, ["c", "a", "b"], "the recent, then by name");
        let mut r = vec![];
        for i in 0..7 {
            remember(&mut r, &i.to_string(), 5);
        }
        remember(&mut r, "4", 5);
        assert_eq!(r, ["4", "6", "5", "3", "2"]);
    }

    #[test]
    fn durations() {
        assert_eq!(ago(40_000), "40s");
        assert_eq!(ago(300_000), "5m");
        assert_eq!(ago(3 * 3_600_000), "3h");
        assert_eq!(ago(2 * 86_400_000), "2d");
    }

    #[test]
    fn the_letters_that_found_a_session_are_its_names() {
        let mut a = s("ahjo-move-fin-terminals");
        a.command = Some("claude".into());
        a.cwd = Some("/srv/harbour".into());
        // The name's letters, not its program's or its folder's.
        assert_eq!(found_in_name(&a, "fin"), vec![10, 11, 12]);
        assert_eq!(found_in_name(&a, "hrbr"), Vec::<usize>::new());
        assert_eq!(found_in_name(&a, "ahjo clau"), vec![0, 1, 2, 3]);
    }

    #[test]
    fn a_screen_tail_skips_empty_rows() {
        assert_eq!(screen_tail("$ ls\na\n$\n\n\n", 2), "a\n$");
        assert_eq!(screen_tail("one\ntwo", 5), "one\ntwo");
        assert_eq!(screen_tail("\n \n", 3), "");
    }
}
