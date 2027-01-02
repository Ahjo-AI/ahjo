//! What the Agent view knows: the folder and harness asked about, what
//! shapes an agent started there, and the one thing opened from it. Plain
//! data and the readings the view draws; nothing here draws or sends.

pub use ahjo_harness_contract::shape::*;
use serde::{Deserialize, Serialize};

/// The most folders the view remembers.
pub const RECENT: usize = 12;

/// What the page keeps in its section of `app.json`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
#[serde(default)]
pub struct Kept {
    /// Folders looked at here, the last first.
    pub recent: Vec<String>,
    pub harness: String,
}

/// The one thing opened beside the anatomy.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Pick {
    #[default]
    None,
    /// An instruction or skill file, by path.
    File(String),
    /// A hook, by its place in its file.
    Hook(String, HookAt),
    /// A new hook, to go in this file.
    NewHook(String),
    /// A setting, by key and file.
    Setting(String, String),
    /// A new setting, to go in this file.
    NewSetting(String),
}

#[derive(Default)]
pub struct ShapeView {
    pub node: String,
    pub dir: String,
    pub harness: String,
    pub shape: Option<Shape>,
    pub error: Option<String>,
    /// The read of `dir` on its way: the last one asked for.
    pub asking: Option<u64>,
    /// The read of a file on its way, likewise.
    pub reading_file: Option<u64>,
    /// How many reads were asked for.
    pub asked: u64,
    pub pick: Pick,
    /// The opened file's text, as read.
    pub file: Option<Text>,
    pub editing: bool,
    /// The file being edited is on its way to the node.
    pub saving: bool,
    /// A hook's or a setting's form is.
    pub sending: bool,
    /// The hooks whose switch is on its way, by file and place: pressed
    /// again it would reach whatever stands there by then.
    pub switching: Vec<(String, HookAt)>,
    /// The editor leaves editing at the next draw, after a save.
    pub close_editor: bool,
    /// The skills list shows only those the agent does not see.
    pub show_off_skills: bool,
    /// Where the page has room for one column only, the part picked is
    /// read in place of the anatomy until Back.
    pub reading: bool,
}

impl ShapeView {
    /// A number for a read, by which its answer is told from an earlier one's.
    pub fn next_read(&mut self) -> u64 {
        self.asked += 1;
        self.asked
    }

    /// The harness shown: Claude Code until another is chosen.
    pub fn harness_id(&self) -> &str {
        match self.harness.as_str() {
            "" => "claude",
            id => id,
        }
    }

    pub fn harness_name(&self) -> &'static str {
        harness(&self.harness).map_or("Claude Code", |h| h.name)
    }

    /// Closes `pick` if it is what is open. An answer that comes after
    /// something else was opened leaves that open.
    pub fn close(&mut self, pick: &Pick) {
        if self.pick == *pick {
            self.pick = Pick::None;
        }
    }

    /// Whether what is open is part of `shape` too, which was just read. A
    /// hook is known by its place alone, so another one there is not it: its
    /// form would mix the two.
    pub fn stays_open(&self, shape: &Shape) -> bool {
        let same = |open: &Hook| {
            let now = |h: &&Hook| h.file == open.file && h.at == open.at;
            shape.hooks.iter().find(now).map(said) == Some(said(open))
        };
        // After a failed read there is nothing to tell the open hook by.
        let hook = || !matches!(self.pick, Pick::Hook(..)) || self.hook().is_some_and(same);
        holds(shape, &self.pick) && hook()
    }

    /// `hook` as a change to it names it: its matcher only to a node that
    /// takes one.
    pub fn was(&self, hook: &Hook) -> HookWas {
        let takes = self.shape.as_ref().is_some_and(|s| s.takes_matcher);
        HookWas {
            run: hook.run.clone(),
            matcher: takes.then(|| hook.matcher.clone().unwrap_or_default()),
        }
    }

    pub fn hook(&self) -> Option<&Hook> {
        let Pick::Hook(file, at) = &self.pick else {
            return None;
        };
        self.shape
            .as_ref()?
            .hooks
            .iter()
            .find(|h| &h.file == file && &h.at == at)
    }

    pub fn setting(&self) -> Option<&Setting> {
        let Pick::Setting(key, file) = &self.pick else {
            return None;
        };
        self.shape
            .as_ref()?
            .settings
            .iter()
            .find(|s| &s.key == key && &s.file == file)
    }
}

/// What a hook's form shows of it, beside its event.
fn said(h: &Hook) -> (&str, Option<&str>, &str, Option<u64>) {
    (&h.kind, h.matcher.as_deref(), &h.run, h.timeout)
}

/// About how many tokens a file of `bytes` costs: four bytes a token.
pub fn tokens(bytes: u64) -> u64 {
    bytes.div_ceil(4)
}

/// A count of tokens as read at a glance: `840`, `9.8k`, `31k`.
pub fn tokens_words(n: u64) -> String {
    match n {
        0..1000 => n.to_string(),
        1000..10_000 => format!("{:.1}k", n as f64 / 1000.),
        _ => format!("{}k", (n + 500) / 1000),
    }
}

/// An estimate, marked as one: `~840`, `~9.8k`. None is `0`.
pub fn about(tokens: u64) -> String {
    match tokens {
        0 => "0".into(),
        n => format!("~{}", tokens_words(n)),
    }
}

/// About how many tokens of instruction files an agent reads at the start:
/// whole files, or what it reads of one it cuts, the memory index at most
/// 25 KB. It is no count of all the
/// harness sends: its own prompt, its tools, the list of skills and what
/// hooks print are in no file listed here.
pub fn start_tokens(shape: &Shape) -> u64 {
    shape
        .instructions
        .iter()
        .filter(|i| i.load == Load::Start && certain(i.basis))
        .map(|i| {
            let read = i.reads.unwrap_or(i.bytes);
            let bytes = if i.origin == Origin::Memory {
                read.min(25 * 1024)
            } else {
                read
            };
            tokens(bytes)
        })
        .sum()
}

/// Whether the state a thing is shown in can be relied on, and so counted.
pub fn certain(basis: Option<Basis>) -> bool {
    basis != Some(Basis::Unknown)
}

/// What to say beside a thing whose state cannot be known, or holds in some
/// modes only: `cannot be known · headless, relay`.
pub fn held(basis: Option<Basis>, modes: &[Mode]) -> Option<String> {
    let mut words: Vec<String> = vec![];
    if !certain(basis) {
        words.push("cannot be known".into());
    }
    if !modes.is_empty() {
        let modes: Vec<&str> = modes.iter().map(|m| m.word()).collect();
        words.push(modes.join(", "));
    }
    (!words.is_empty()).then(|| words.join(" · "))
}

/// `why` and [`held`] as one line.
pub fn why(why: Option<&str>, basis: Option<Basis>, modes: &[Mode]) -> Option<String> {
    let parts: Vec<String> = [why.map(str::to_owned), held(basis, modes)]
        .into_iter()
        .flatten()
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Whether any part of `shape` follows from the harness's rules alone.
pub fn inferred(shape: &Shape) -> bool {
    let of = |basis: Option<Basis>| basis == Some(Basis::Inferred);
    shape.instructions.iter().any(|i| of(i.basis))
        || shape.skills.iter().any(|s| of(s.basis))
        || shape.hooks.iter().any(|h| of(h.basis))
        || shape.settings.iter().any(|s| of(s.basis))
        || shape.servers.iter().any(|s| of(s.basis))
}

/// Whether Ahjo changes what this harness reads, or only shows it.
pub fn edits(named: &str) -> bool {
    harness(named).is_some_and(|h| h.edits)
}

/// `text` with every path in it that is under the home folder as `~/…`.
pub fn at_home(text: &str, home: &str) -> String {
    if matches!(home, "" | "/") {
        return text.to_owned();
    }
    let under = format!("{home}/");
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(&under) {
        let (before, found) = rest.split_at(at);
        out.push_str(before);
        // A path begins here, and does not go on (`/mnt/home/u/x`).
        let begins = |c: char| c.is_whitespace() || "([{<\"'`=:,;".contains(c);
        let whole = out.chars().next_back().is_none_or(begins);
        // The slash stays: another path may not begin at it.
        out.push_str(if whole { "~" } else { home });
        rest = &found[home.len()..];
    }
    out + rest
}

/// A path as the user reads it: under the project as `./…`, under
/// the home folder as `~/…`.
pub fn short(path: &str, root: Option<&str>, home: &str) -> String {
    // A memory's folder is named for the whole project path: said once.
    if let Some((before, after)) = path.split_once("/.claude/projects/")
        && let Some((_, rest)) = after.split_once('/')
    {
        let shown = short(before, root, home);
        return format!("{shown}/.claude/…/{rest}");
    }
    if let Some(r) = root
        && let Some(rest) = path.strip_prefix(r)
        && let Some(rest) = rest.strip_prefix('/')
    {
        return format!("./{rest}");
    }
    if !home.is_empty()
        && let Some(rest) = path.strip_prefix(home)
    {
        if rest.is_empty() {
            return "~".into();
        }
        if let Some(rest) = rest.strip_prefix('/') {
            return format!("~/{rest}");
        }
    }
    path.to_owned()
}

/// The hooks by event, in the order the harness's events come in a
/// session, then any other events in the files.
pub fn by_event<'a>(harness: &str, hooks: &'a [Hook]) -> Vec<(String, Vec<&'a Hook>)> {
    let mut order: Vec<String> = events(harness).iter().map(|e| (*e).to_owned()).collect();
    for h in hooks {
        if !order.contains(&h.event) {
            order.push(h.event.clone());
        }
    }
    order
        .into_iter()
        .filter_map(|e| {
            let mine: Vec<&Hook> = hooks.iter().filter(|h| h.event == e).collect();
            (!mine.is_empty()).then_some((e, mine))
        })
        .collect()
}

/// The hooks just `read`, in the order they are `shown`: one that is
/// switched moves in its file, or to those kept aside, and its row stays
/// under the pointer all the same. What is new comes last.
pub fn in_place(shown: &[Hook], read: Vec<Hook>) -> Vec<Hook> {
    fn same(a: &Hook, b: &Hook) -> bool {
        (&a.file, &a.event, &a.at.name) == (&b.file, &b.event, &b.at.name) && said(a) == said(b)
    }
    type Rule = fn(&Hook, &Hook) -> bool;
    // Of two that are alike, the one that is on is told by that. One that
    // was edited is told by its place.
    let as_on: Rule = |a, b| same(a, b) && a.on == b.on;
    let at: Rule = |a, b| a.file == b.file && a.at == b.at;
    let mut read: Vec<Option<Hook>> = read.into_iter().map(Some).collect();
    let mut rows: Vec<Option<Hook>> = vec![None; shown.len()];
    for rule in [as_on, same, at] {
        for (row, was) in rows.iter_mut().zip(shown).filter(|(row, _)| row.is_none()) {
            let is_it = |h: &&mut Option<Hook>| h.as_ref().is_some_and(|h| rule(was, h));
            *row = read.iter_mut().find(is_it).and_then(Option::take);
        }
    }
    rows.into_iter().chain(read).flatten().collect()
}

/// What happens when, in words: `before a tool runs`.
pub fn event_words(event: &str) -> &'static str {
    match event {
        "SessionStart" => "when a session starts",
        "SessionEnd" => "when a session ends",
        "UserPromptSubmit" => "when you send a prompt",
        "PreToolUse" => "before a tool runs",
        "PostToolUse" => "after a tool runs",
        "PostToolUseFailure" => "after a tool fails",
        "PermissionRequest" => "when it asks permission",
        "Notification" => "when it notifies you",
        "SubagentStart" => "when a subagent starts",
        "SubagentStop" => "when a subagent stops",
        "Stop" => "when it stops to wait for you",
        "PreCompact" => "before it compacts",
        "PostCompact" => "after it compacts",
        _ => "",
    }
}

/// A setting's value as one line: strings bare, the rest as JSON.
pub fn value_words(v: &serde_json::Value) -> String {
    match v {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// A skill's or document's text without its front matter, to read.
pub fn without_front_matter(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("---\n") else {
        return text;
    };
    match rest.find("\n---") {
        Some(end) => {
            let after = &rest[end + 4..];
            after.strip_prefix('\n').unwrap_or(after)
        }
        None => text,
    }
}

/// The file the reader opens on when nothing is picked: the instruction
/// file closest to the folder that the harness reads at the start (the
/// project's own, not one it imports), else the first one read.
pub fn opening(shape: &Shape) -> Option<String> {
    let within = shape.root.as_deref().unwrap_or(&shape.dir);
    shape
        .instructions
        .iter()
        .rfind(|i| {
            i.load == Load::Start
                && i.origin != Origin::Import
                && i.path.starts_with(&format!("{within}/"))
        })
        .or_else(|| shape.instructions.iter().find(|i| i.load == Load::Start))
        .map(|i| i.path.clone())
}

/// Whether what is picked is part of `shape`: a file it reads or a skill
/// it sees, a hook or setting it has, or a new one for a file it reads.
/// What another harness or folder showed is not, and is not kept open.
pub fn holds(shape: &Shape, pick: &Pick) -> bool {
    let has_file = |path: &str| shape.files.iter().any(|f| f.path == path);
    match pick {
        Pick::None => true,
        Pick::File(path) => {
            shape.instructions.iter().any(|i| &i.path == path)
                || shape.skills.iter().any(|s| &s.path == path)
        }
        Pick::Hook(file, at) => shape.hooks.iter().any(|h| &h.file == file && &h.at == at),
        Pick::Setting(key, file) => shape
            .settings
            .iter()
            .any(|s| &s.key == key && &s.file == file),
        Pick::NewHook(file) | Pick::NewSetting(file) => edits(&shape.harness) && has_file(file),
    }
}

/// The folders the list offers: running agents' first, then recent ones,
/// each once.
pub fn offered(running: &[(String, String)], recent: &[String]) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for f in running.iter().map(|(f, _)| f).chain(recent) {
        if !out.contains(f) {
            out.push(f.clone());
        }
    }
    out
}

/// `dir` first among the recent folders, at most [`RECENT`] of them.
pub fn remember(recent: &mut Vec<String>, dir: &str) {
    recent.retain(|d| d != dir);
    recent.insert(0, dir.to_owned());
    recent.truncate(RECENT);
}

/// The harness a session runs, from its command, if this page reads it.
/// Claude Code and Codex are known by any command that holds their name,
/// the others by the program's own name.
pub fn harness_of(command: &str) -> Option<&'static str> {
    let command = command.to_ascii_lowercase();
    let program = command.split_whitespace().next().unwrap_or_default();
    let program = program.rsplit(['/', '\\']).next().unwrap_or_default();
    HARNESSES
        .iter()
        .filter(|h| h.reads)
        .find(|h| match h.id {
            "claude" | "codex" => command.contains(h.id),
            id => program == id || program == h.session,
        })
        .map(|h| h.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An older node refuses a change that names a matcher, so it is sent
    /// none (ahjo-8n1wd).
    #[test]
    fn a_matcher_is_named_to_a_node_that_takes_one() {
        let hook = Hook::default();
        for (takes_matcher, matcher) in [(false, None), (true, Some(String::new()))] {
            let shape = Shape {
                takes_matcher,
                ..Shape::default()
            };
            let state = ShapeView {
                shape: Some(shape),
                ..ShapeView::default()
            };
            assert_eq!(state.was(&hook).matcher, matcher);
        }
        let switch = ahjo_harness_contract::commands::SwitchHook {
            harness: "claude".into(),
            file: "f".into(),
            event: "Stop".into(),
            group: 0,
            index: 0,
            was: "x".into(),
            matcher: None,
            parked: None,
            on: true,
        };
        let sent = serde_json::to_value(&switch).unwrap();
        assert!(sent.get("matcher").is_none(), "{sent}");
    }

    #[test]
    fn a_reason_names_files_as_the_user_reads_them() {
        let why = "url in /home/u/.pi/agent/mcp.json is not an address";
        let shown = "url in ~/.pi/agent/mcp.json is not an address";
        assert_eq!(at_home(why, "/home/u"), shown);
        assert_eq!(at_home(why, ""), why);
        for whole in ["in /home/ulla/x", "in /mnt/home/u/x", "/home/u/home/u"] {
            let shown = whole.replace("/home/u/home", "~/home");
            assert_eq!(at_home(whole, "/home/u"), shown);
        }
        let two = "/home/u/a, shadowed by (/home/u/b)";
        assert_eq!(at_home(two, "/home/u"), "~/a, shadowed by (~/b)");
    }

    #[test]
    fn paths_read_from_the_project_or_home() {
        assert_eq!(
            short("/srv/p/AGENTS.md", Some("/srv/p"), "/home/u"),
            "./AGENTS.md"
        );
        assert_eq!(
            short("/home/u/.claude/CLAUDE.md", Some("/srv/p"), "/home/u"),
            "~/.claude/CLAUDE.md"
        );
        assert_eq!(
            short("/srv/AGENTS.md", Some("/srv/p"), "/home/u"),
            "/srv/AGENTS.md"
        );
        assert_eq!(short("/home/user2/x", None, "/home/u"), "/home/user2/x");
        assert_eq!(
            short(
                "/home/u/.claude/projects/-srv-p/memory/MEMORY.md",
                Some("/srv/p"),
                "/home/u"
            ),
            "~/.claude/…/memory/MEMORY.md"
        );
    }

    #[test]
    fn tokens_read_at_a_glance() {
        assert_eq!(tokens_words(tokens(3000)), "750");
        assert_eq!(tokens_words(9800), "9.8k");
        assert_eq!(tokens_words(31_400), "31k");
    }

    #[test]
    fn the_estimate_is_of_the_files_read_at_the_start() {
        let mut shape = Shape::default();
        assert_eq!(about(start_tokens(&shape)), "0");
        let file = |load, origin, bytes| Instruction {
            load,
            origin,
            bytes,
            ..Instruction::default()
        };
        shape.instructions = vec![
            file(Load::Start, Origin::User, 26),
            file(Load::Later, Origin::Project, 4000),
            file(Load::Off, Origin::Project, 4000),
        ];
        assert_eq!(about(start_tokens(&shape)), "~7");
        // Of the memory index no more is read than its first 25 KB.
        shape.instructions = vec![file(Load::Start, Origin::Memory, 100 * 1024)];
        assert_eq!(about(start_tokens(&shape)), "~6.4k");
        // Of a file the harness cuts, what is left.
        shape.instructions = vec![Instruction {
            reads: Some(32 * 1024),
            ..file(Load::Start, Origin::Project, 100 * 1024)
        }];
        assert_eq!(about(start_tokens(&shape)), "~8.2k");
    }

    #[test]
    fn the_reader_opens_on_the_folders_own_instructions() {
        let file = |path: &str, load, from: Option<&str>| Instruction {
            path: path.into(),
            load,
            origin: from.map_or(Origin::Project, |_| Origin::Import),
            from: from.map(str::to_owned),
            ..Instruction::default()
        };
        let mut shape = Shape {
            dir: "/w/garden/beds".into(),
            root: Some("/w/garden".into()),
            instructions: vec![
                file("/home/u/.claude/CLAUDE.md", Load::Start, None),
                file("/w/garden/CLAUDE.md", Load::Start, None),
                file(
                    "/w/garden/AGENTS.md",
                    Load::Start,
                    Some("/w/garden/CLAUDE.md"),
                ),
                file("/w/garden/beds/deep/CLAUDE.md", Load::Later, None),
            ],
            ..Shape::default()
        };
        assert_eq!(opening(&shape).as_deref(), Some("/w/garden/CLAUDE.md"));
        // One that a settings file names is the folder's own all the same.
        shape.instructions.push(Instruction {
            from: Some("/home/u/.codex/config.toml".into()),
            ..file("/w/garden/beds/TEAM.md", Load::Start, None)
        });
        assert_eq!(opening(&shape).as_deref(), Some("/w/garden/beds/TEAM.md"));
        shape.instructions.truncate(1);
        assert_eq!(
            opening(&shape).as_deref(),
            Some("/home/u/.claude/CLAUDE.md")
        );
        shape.instructions.clear();
        assert_eq!(opening(&shape), None);
    }

    #[test]
    fn what_cannot_be_known_is_said_and_not_counted() {
        let file = |basis| Instruction {
            bytes: 400,
            basis,
            ..Instruction::default()
        };
        let shape = Shape {
            instructions: vec![
                file(None),
                file(Some(Basis::Inferred)),
                file(Some(Basis::Unknown)),
            ],
            ..Shape::default()
        };
        assert_eq!(start_tokens(&shape), 200);
        assert_eq!(why(None, None, &[]), None);
        assert_eq!(why(Some("a rule"), None, &[]).as_deref(), Some("a rule"));
        assert_eq!(
            why(
                Some("trust is not in a file"),
                Some(Basis::Unknown),
                &[Mode::Headless, Mode::Relay]
            )
            .as_deref(),
            Some("trust is not in a file · cannot be known · headless, relay")
        );
    }

    #[test]
    fn a_new_hook_is_kept_open_only_for_a_harness_ahjo_edits() {
        let shape = |harness: &str| Shape {
            harness: harness.into(),
            files: vec![Source {
                path: "/f".into(),
                hooks: true,
                ..Source::default()
            }],
            ..Shape::default()
        };
        for pick in [Pick::NewHook("/f".into()), Pick::NewSetting("/f".into())] {
            assert!(holds(&shape("claude"), &pick));
            assert!(!holds(&shape("grok"), &pick));
        }
    }

    #[test]
    fn an_open_hook_stays_only_while_it_is_known_to_be_the_same() {
        let shape = |run: &str| Shape {
            hooks: vec![Hook {
                file: "/f".into(),
                run: run.into(),
                ..Hook::default()
            }],
            ..Shape::default()
        };
        let mut view = ShapeView {
            pick: Pick::Hook("/f".into(), Hook::default().at),
            shape: Some(shape("a")),
            ..ShapeView::default()
        };
        assert!(view.stays_open(&shape("a")));
        assert!(!view.stays_open(&shape("b")));
        // Its form would go on showing the timeout it was opened with.
        let mut timed = shape("a");
        timed.hooks[0].timeout = Some(9);
        assert!(!view.stays_open(&timed));
        // A read that failed left nothing to compare with.
        view.shape = None;
        assert!(!view.stays_open(&shape("a")));
        view.pick = Pick::None;
        assert!(view.stays_open(&shape("a")));
    }

    #[test]
    fn a_session_opens_the_harness_its_command_runs() {
        assert_eq!(harness_of("claude"), Some("claude"));
        assert_eq!(harness_of("/opt/Claude-Code/run"), Some("claude"));
        assert_eq!(harness_of("node /usr/bin/codex"), Some("codex"));
        for other in ["", "zsh", "pip", "python"] {
            assert_eq!(harness_of(other), None, "{other}");
        }
        for h in HARNESSES {
            assert_eq!(harness_of(h.id), h.reads.then_some(h.id));
        }
    }

    #[test]
    fn recent_folders_keep_the_last_first_once() {
        let mut r = vec!["/a".to_string(), "/b".to_string()];
        remember(&mut r, "/b");
        assert_eq!(r, ["/b", "/a"]);
        assert_eq!(
            offered(
                &[
                    ("/c".into(), "claude".into()),
                    ("/a".into(), "codex".into())
                ],
                &r
            ),
            ["/c", "/a", "/b"]
        );
    }

    #[test]
    fn a_hook_keeps_its_row_when_it_moves_in_its_file() {
        let hook = |run: &str, index: usize, parked: bool| Hook {
            run: run.into(),
            on: !parked,
            at: HookAt {
                index,
                parked,
                ..HookAt::default()
            },
            ..Hook::default()
        };
        let (on, off) = (
            |run: &str, index| hook(run, index, false),
            |run: &str, index| hook(run, index, true),
        );
        let shown = [on("a", 0), on("b", 1)];
        // The first switched off, and on again: it goes last in the file.
        let after = in_place(&shown, vec![on("b", 0), off("a", 0)]);
        assert_eq!(after, [off("a", 0), on("b", 0)]);
        let back = in_place(&after, vec![on("b", 0), on("a", 1)]);
        assert_eq!(back, [on("a", 1), on("b", 0)]);
        // Of two alike, the one switched off is the one that stays off.
        let twins = [off("a", 0), on("a", 1)];
        let read = in_place(&twins, vec![on("a", 0), off("a", 0)]);
        assert_eq!(read, [off("a", 0), on("a", 0)]);
        // One edited keeps its row, one gone leaves, a new one comes last.
        let read = in_place(&back, vec![on("new", 2), on("b2", 0)]);
        assert_eq!(read, [on("b2", 0), on("new", 2)]);
    }

    #[test]
    fn hooks_come_in_session_order() {
        let hook = |e: &str| Hook {
            event: e.into(),
            ..Hook::default()
        };
        let hooks = [hook("PreToolUse"), hook("Custom"), hook("SessionStart")];
        let order: Vec<String> = by_event("claude", &hooks)
            .into_iter()
            .map(|(e, _)| e)
            .collect();
        assert_eq!(order, ["SessionStart", "PreToolUse", "Custom"]);
    }
}
