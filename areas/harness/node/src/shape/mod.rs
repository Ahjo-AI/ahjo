//! What shapes an agent started in a folder, read the way each harness
//! reads it, one file each, and the edits the page makes to it (`edit`).
//! The rules and what each rests on are written beside the code that
//! follows them.
//!
//! A reader takes everything from files, under [`Roots`]. It never starts
//! the harness, since a chat can ask for a shape, and never opens the file
//! its sign-in is in (`crate::tools`). It lists every settings,
//! hooks and servers file it read in [`Shape::files`], and what it could
//! not read in [`Shape::notes`], without quoting it ([`unread`],
//! [`json_file`], [`toml_file`]).
//!
//! What may be a secret is taken out of its answer here ([`secret`]), and
//! what comes from a file a chat may not see in `commands`. That one goes
//! by paths, so a reader gives them whole: a reason (`why`) that repeats a
//! file's value or rests on it names the file, an instruction file that is
//! read because another names it has that one as its `from`, and a
//! [`Fact`]'s `from` is the file's path and nothing else.
//!
//! [`Fact`]: ahjo_harness_contract::shape::Fact

mod agy;
mod claude;
mod codex;
pub mod commands;
pub mod edit;
mod freehand;
mod grok;
mod kept;
mod pi;
mod secret;

use ahjo_core::Error;
use ahjo_harness_contract::shape::{
    HARNESSES, Harness, INVALID, Instruction, Load, Origin, SeenSkill, Shape, Source, harness,
};
use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};

use super::Home;

/// Where the administrator's files are. Tests leave them where they are:
/// a scratch home never has them.
pub struct Roots {
    pub home: Home,
    pub claude_managed: PathBuf,
    pub codex_system: PathBuf,
    /// The folder of every other harness's own system folder.
    pub etc: PathBuf,
    /// The node's own environment, for the variables that move a harness's
    /// folder. An agent in a terminal has its shell's, which the node
    /// cannot see. Empty for a node told which home to read.
    pub env: BTreeMap<String, String>,
    /// Hooks switched off where the harness has no switch of its own.
    pub parked: PathBuf,
}

impl Roots {
    /// `node` is the node's own folder, where switched-off hooks wait.
    pub fn new(home: Home, node: &Path, env: BTreeMap<String, String>) -> Self {
        let (claude_managed, etc) = if cfg!(windows) {
            (
                PathBuf::from(r"C:\Program Files\ClaudeCode"),
                PathBuf::from(r"C:\ProgramData"),
            )
        } else {
            (PathBuf::from("/etc/claude-code"), PathBuf::from("/etc"))
        };
        Self {
            home,
            claude_managed,
            codex_system: etc.join("codex"),
            etc,
            env,
            // Preserve the existing on-disk location of switched-off hooks.
            parked: node.join("agents").join("hooks-off.json"),
        }
    }
}

/// What shapes the harness `named` started in `dir`.
pub fn read(roots: &Roots, dir: &str, named: &str) -> Result<Shape, Error> {
    let dir = folder(&roots.home, dir)?;
    let harness = known(named)?;
    if !harness.reads {
        return Err(Error::new(
            INVALID,
            format!(
                "Ahjo does not read what {} gets yet; it reads {}",
                harness.name,
                one_of(|h| h.reads, |h| h.name)
            ),
        ));
    }
    let mut shape = match harness.id {
        "claude" => claude::read(roots, &dir),
        "codex" => codex::read(roots, &dir),
        "grok" => grok::read(roots, &dir),
        "pi" => pi::read(roots, &dir),
        "agy" => agy::read(roots, &dir),
        "freehand" => freehand::read(roots, &dir),
        other => unreachable!("{other} has no reader"),
    };
    for fact in &mut shape.facts {
        if let Some(rest) = fact.from.strip_prefix("~/") {
            fact.from = shown(&roots.home.dir.join(rest));
        }
    }
    secret::hide(&mut shape, harness.edits);
    shape.dir = dir.to_string_lossy().into_owned();
    shape.harness = harness.id.to_owned();
    shape.home_dir = roots.home.dir.to_string_lossy().into_owned();
    Ok(shape)
}

/// The harness `named` by any of its names.
pub fn known(named: &str) -> Result<&'static Harness, Error> {
    harness(named).ok_or_else(|| {
        Error::new(
            INVALID,
            format!("no harness {named:?}: {}", one_of(|h| h.reads, |h| h.id)),
        )
    })
}

/// The harnesses that `pass`, `a, b or c`.
fn one_of(pass: fn(&Harness) -> bool, word: fn(&Harness) -> &'static str) -> String {
    let all: Vec<&str> = HARNESSES.iter().filter(|h| pass(h)).map(word).collect();
    match all.split_last() {
        Some((last, [])) => (*last).to_owned(),
        Some((last, first)) => format!("{} or {last}", first.join(", ")),
        None => String::new(),
    }
}

/// The folder as an absolute path: `~` is the home folder, `.` and `..`
/// are taken out. It must be a folder that is there.
pub fn folder(home: &Home, dir: &str) -> Result<PathBuf, Error> {
    let dir = dir.trim();
    let path = if dir == "~" {
        home.dir.clone()
    } else if let Some(rest) = dir.strip_prefix("~/") {
        home.dir.join(rest)
    } else {
        PathBuf::from(dir)
    };
    if !path.is_absolute() {
        return Err(Error::new(
            INVALID,
            format!("{dir:?} is not a full path; type one such as ~/project"),
        ));
    }
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                clean.pop();
            }
            Component::CurDir => {}
            other => clean.push(other),
        }
    }
    if !clean.is_dir() {
        return Err(Error::new(
            ahjo_harness_contract::shape::NOT_FOUND,
            format!("{} is not a folder", clean.display()),
        ));
    }
    Ok(clean)
}

/// The folder and every folder above it, the top first.
pub fn ancestors(dir: &Path) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = dir.ancestors().map(Path::to_owned).collect();
    all.reverse();
    all
}

/// The nearest folder at or above `dir` holding `.git`.
pub fn git_root(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|d| d.join(".git").exists())
        .map(Path::to_owned)
}

/// The repository a worktree belongs to: a `.git` file naming
/// `<repo>/.git/worktrees/<name>` gives `<repo>`. A `.git` folder gives its
/// own folder, and so does the `.git` file of a submodule, which names a
/// folder under `<outer>/.git/modules` and is a repository of its own.
pub fn main_root(root: &Path) -> PathBuf {
    let main = || {
        let text = std::fs::read_to_string(root.join(".git")).ok()?;
        let own = root.join(text.trim().strip_prefix("gitdir:")?.trim());
        let worktrees = own.parent().filter(|at| at.ends_with("worktrees"))?;
        let git = worktrees.parent().filter(|at| at.ends_with(".git"))?;
        git.parent().map(Path::to_owned)
    };
    main().unwrap_or_else(|| root.to_owned())
}

/// Where a path leads when it, or a folder on the way to it, is a link.
pub fn target(path: &Path) -> Option<PathBuf> {
    let real = path.canonicalize().ok()?;
    (real != path).then_some(real)
}

pub fn shown(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// An instruction file as found, if it is there.
pub fn instruction(path: &Path, origin: Origin, load: Load) -> Option<Instruction> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let lines = std::fs::read(path)
        .map(|b| {
            let breaks = b.iter().filter(|&&c| c == b'\n').count();
            (breaks + usize::from(b.last().is_some_and(|&c| c != b'\n'))) as u32
        })
        .unwrap_or(0);
    Some(Instruction {
        path: shown(path),
        target: target(path).map(|p| shown(&p)),
        origin,
        load,
        bytes: meta.len(),
        lines,
        why: None,
        from: None,
        ..Instruction::default()
    })
}

/// A file read for hooks or settings.
pub fn source(path: &Path, origin: Origin, hooks: bool) -> Source {
    Source {
        path: shown(path),
        origin,
        present: path.is_file(),
        hooks,
    }
}

/// The front matter of a `SKILL.md`: its `key: value` lines, a folded or
/// literal block (`>` or `|`) joined into one line.
pub fn front_matter(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return out;
    }
    let body: Vec<&str> = lines.take_while(|l| l.trim() != "---").collect();
    let mut i = 0;
    while i < body.len() {
        let line = body[i];
        i += 1;
        if line.starts_with([' ', '\t']) {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        let value = if value.is_empty() || value.starts_with(['>', '|']) {
            let mut parts = vec![];
            while i < body.len() && (body[i].starts_with([' ', '\t']) || body[i].trim().is_empty())
            {
                parts.push(body[i].trim());
                i += 1;
            }
            parts.join(" ").trim().to_owned()
        } else {
            value.trim_matches(['"', '\'']).to_owned()
        };
        out.insert(key.trim().to_owned(), value);
    }
    out
}

/// The skills in a skills folder: each entry holding a `SKILL.md`,
/// following links. `prefix` names a plugin's skills (`plugin:`).
pub fn skills_in(folder: &Path, origin: Origin, prefix: &str) -> Vec<SeenSkill> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return vec![];
    };
    let mut out: Vec<SeenSkill> = entries
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| {
            let file = e.path().join("SKILL.md");
            let text = std::fs::read_to_string(&file).ok()?;
            let front = front_matter(&text);
            let dir_name = e.file_name().to_string_lossy().into_owned();
            let name = front
                .get("name")
                .filter(|n| !n.is_empty())
                .cloned()
                .unwrap_or(dir_name);
            Some(SeenSkill {
                name: format!("{prefix}{name}"),
                description: front.get("description").cloned().unwrap_or_default(),
                path: shown(&file),
                target: target(&e.path()).map(|p| shown(&p)),
                origin,
                load: Load::Start,
                why: (front.get("disable-model-invocation").map(String::as_str) == Some("true"))
                    .then(|| "only when asked for by name".to_owned()),
                ..SeenSkill::default()
            })
        })
        .collect();
    // The disk lists a folder in any order: of two with one name the same
    // one comes first every time.
    out.sort_by(|a, b| (&a.name, &a.path).cmp(&(&b.name, &b.path)));
    out
}

/// Marks each skill whose name an earlier one already took as shadowed by
/// it: `skills` comes in the harness's order of precedence.
pub fn shadow(skills: &mut [SeenSkill]) {
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for s in skills.iter_mut() {
        if let Some(first) = seen.get(&s.name) {
            if s.load != Load::Off {
                s.load = Load::Off;
                s.why = Some(format!("shadowed by {first}"));
            }
        } else {
            seen.insert(s.name.clone(), s.path.clone());
        }
    }
}

/// `pattern` matches `path`: `**` crosses folders, `*` and `?` do not.
pub fn glob(pattern: &str, path: &str) -> bool {
    fn go(p: &[u8], s: &[u8]) -> bool {
        match p {
            [] => s.is_empty(),
            [b'*', b'*', rest @ ..] => {
                let rest = rest.strip_prefix(b"/").unwrap_or(rest);
                (0..=s.len()).any(|i| go(rest, &s[i..]))
            }
            [b'*', rest @ ..] => (0..=s.len())
                .take_while(|&i| i == 0 || s[i - 1] != b'/')
                .any(|i| go(rest, &s[i..])),
            [b'?', rest @ ..] => !s.is_empty() && s[0] != b'/' && go(rest, &s[1..]),
            [c, rest @ ..] => s.first() == Some(c) && go(rest, &s[1..]),
        }
    }
    go(pattern.as_bytes(), path.as_bytes())
}

/// Folders under `dir`, at most `depth` down and `most` in all, leaving out
/// hidden ones and build output: where instructions that load later are.
pub fn below(dir: &Path, depth: usize, most: usize) -> Vec<PathBuf> {
    const SKIP: &[&str] = &[
        "node_modules",
        "target",
        "dist",
        "build",
        "vendor",
        "__pycache__",
    ];
    let mut out = vec![];
    let mut level = vec![dir.to_owned()];
    for _ in 0..depth {
        let mut next = vec![];
        for d in &level {
            let Ok(entries) = std::fs::read_dir(d) else {
                continue;
            };
            let mut found: Vec<PathBuf> = entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .filter(|e| {
                    let n = e.file_name().to_string_lossy().into_owned();
                    !n.starts_with('.') && !SKIP.contains(&n.as_str())
                })
                .map(|e| e.path())
                .collect();
            found.sort();
            next.extend(found);
            if out.len() + next.len() >= most {
                break;
            }
        }
        next.truncate(most.saturating_sub(out.len()));
        out.extend(next.iter().cloned());
        if out.len() >= most || next.is_empty() {
            break;
        }
        level = next;
    }
    out
}

const UNREAD: &str = " does not read as ";

/// The note that the file `path` could not be read as `what`.
pub fn unread(path: &Path, what: &str) -> String {
    format!("{}{UNREAD}{what}", path.display())
}

/// The files a note names: the one [`unread`] is about, or every full path
/// among a reader's own words. `/clear` is a command and no file; a pattern
/// (`/srv/p/vendor/**`) names the folder it starts in.
pub fn noted(note: &str) -> Vec<&str> {
    if let Some((path, _)) = note.split_once(UNREAD) {
        return vec![path];
    }
    note.split_whitespace()
        .map(|word| word.trim_matches(|c: char| ".,:;()'\"`".contains(c)))
        .map(|word| match word.find('*') {
            Some(star) => word[..star].rsplit_once('/').map_or("", |(dir, _)| dir),
            None => word,
        })
        .filter(|word| Path::new(word).is_absolute() && Path::new(word).components().count() > 2)
        .collect()
}

/// A JSON file as a value: none when it is not there; a note when it does
/// not read.
pub fn json_file(path: &Path, notes: &mut Vec<String>) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str(&text) {
        Ok(v) => Some(v),
        Err(e) => {
            notes.push(unread(path, &format!("JSON: {e}")));
            None
        }
    }
}

/// A TOML file as JSON: none when it is not there; a note when it does not
/// read, with the line's number and not its text, which may hold a secret.
pub fn toml_file(path: &Path, notes: &mut Vec<String>) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(path).ok()?;
    let value = toml_value(path, &text);
    value.map_err(|note| notes.push(note)).ok()
}

/// The TOML `text` of the file `path` as JSON, or the note why not.
pub fn toml_value(path: &Path, text: &str) -> Result<serde_json::Value, String> {
    let value = toml::from_str::<toml::Value>(text)
        .map_err(|e| unread(path, &format!("TOML{}", line_of(text, e.span()))))?;
    serde_json::to_value(value).map_err(|_| unread(path, "TOML"))
}

/// `: line 3`, where `span` begins in `text`.
fn line_of(text: &str, span: Option<std::ops::Range<usize>>) -> String {
    span.map_or_else(String::new, |span| {
        let before = text.get(..span.start).unwrap_or(text);
        format!(": line {}", before.matches('\n').count() + 1)
    })
}

/// The `@path` imports in an instruction file's text, outside code: a
/// path after `@` that starts with `/`, `~/`, `./`, `../` or a word, as
/// written.
pub fn imports(text: &str) -> Vec<String> {
    let mut out = vec![];
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        let mut in_code = false;
        let bytes: Vec<char> = line.chars().collect();
        let mut i = 0;
        while i < bytes.len() {
            let c = bytes[i];
            if c == '`' {
                in_code = !in_code;
            } else if c == '@' && !in_code && (i == 0 || bytes[i - 1].is_whitespace()) {
                let mut j = i + 1;
                let mut word = String::new();
                while j < bytes.len() {
                    let ch = bytes[j];
                    if ch == '\\' && j + 1 < bytes.len() && bytes[j + 1] == ' ' {
                        word.push(' ');
                        j += 2;
                        continue;
                    }
                    if ch.is_whitespace() {
                        break;
                    }
                    word.push(ch);
                    j += 1;
                }
                let word = word
                    .trim_end_matches([',', ';', ')', ':'])
                    .trim_end_matches('.')
                    .to_owned();
                if word.contains('/') || word.contains('.') {
                    out.push(word);
                }
                i = j;
                continue;
            }
            i += 1;
        }
    }
    out
}

/// Each file `file` imports, then what they import, `hops` deep, after it.
pub fn with_imports(home: &Home, file: Instruction, hops: usize, out: &mut Vec<Instruction>) {
    let path = PathBuf::from(&file.path);
    let load = file.load;
    let text = if load == Load::Off {
        String::new()
    } else {
        std::fs::read_to_string(&path).unwrap_or_default()
    };
    out.push(file);
    if hops == 0 {
        return;
    }
    let base = path.parent().map(Path::to_owned).unwrap_or_default();
    for written in imports(&text) {
        let to = if let Some(rest) = written.strip_prefix("~/") {
            home.dir.join(rest)
        } else if written.starts_with('/') {
            PathBuf::from(&written)
        } else {
            base.join(&written)
        };
        if out.iter().any(|i| Path::new(&i.path) == to) {
            continue;
        }
        if let Some(mut i) = instruction(&to, Origin::Import, load) {
            i.from = Some(shown(&path));
            with_imports(home, i, hops - 1, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_note_names_whole_files_and_the_folder_a_pattern_starts_in() {
        assert_eq!(
            noted("shadowed by `/srv/p/a.md`, not by /clear"),
            ["/srv/p/a.md"]
        );
        assert_eq!(
            noted("left out by claudeMdExcludes /srv/p/vendor/**/*.md in /home/u/s.json"),
            ["/srv/p/vendor", "/home/u/s.json"]
        );
        assert!(noted("left out by claudeMdExcludes **/x.md or /**").is_empty());
    }

    #[test]
    fn globs_cross_folders_only_with_two_stars() {
        assert!(glob("/home/p/AGENTS.md", "/home/p/AGENTS.md"));
        assert!(glob("**/vendor/**", "/srv/x/vendor/a/CLAUDE.md"));
        assert!(glob("/srv/*/CLAUDE.md", "/srv/a/CLAUDE.md"));
        assert!(!glob("/srv/*/CLAUDE.md", "/srv/a/b/CLAUDE.md"));
        assert!(glob("/srv/?/x", "/srv/a/x"));
    }

    #[test]
    fn imports_skip_code_and_addresses() {
        let text = "See @docs/a.md and @~/notes.md.\n`@not/this.md`\n```\n@nor/this.md\n```\nmail me@host.com @./b.md";
        assert_eq!(imports(text), ["docs/a.md", "~/notes.md", "./b.md"]);
    }

    #[test]
    fn a_worktree_belongs_to_its_repository_and_a_submodule_to_itself() {
        let at = std::env::temp_dir().join(format!("ahjo-main-root-{}", std::process::id()));
        let repo = at.join("repo");
        let named = |folder: &str, git: &str| {
            let root = at.join(folder);
            std::fs::create_dir_all(&root).unwrap();
            std::fs::write(root.join(".git"), format!("gitdir: {git}\n")).unwrap();
            main_root(&root)
        };
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        assert_eq!(main_root(&repo), repo);
        let worktree = repo.join(".git/worktrees/one");
        assert_eq!(named("one", &worktree.to_string_lossy()), repo);
        let outer = "../.git/modules/part";
        assert_eq!(named("repo/part", outer), repo.join("part"));
        std::fs::remove_dir_all(at).unwrap();
    }

    #[test]
    fn front_matter_reads_plain_quoted_and_folded_values() {
        let text = "---\nname: x\ndescription: >\n  Two\n  lines.\nuser-invocable: \"false\"\n---\nbody: no\n";
        let f = front_matter(text);
        assert_eq!(f["name"], "x");
        assert_eq!(f["description"], "Two lines.");
        assert_eq!(f["user-invocable"], "false");
        assert!(!f.contains_key("body"));
    }
}
