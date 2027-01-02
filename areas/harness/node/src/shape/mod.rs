//! What shapes an agent started in a folder, read the way each harness
//! reads it, one file each, and the edits the page makes to it (`edit`).
//! The rules and what each rests on are written beside the code that
//! follows them.
//!
//! A reader takes everything from files, under [`Roots`]. It never starts
//! the harness, since a chat can ask for a shape (`checked` alone does, for
//! its version), and never opens the file its sign-in is in
//! (`crate::tools`). It lists every settings,
//! hooks and servers file it read in [`Shape::files`], and what it could
//! not read in [`Shape::notes`], without quoting it ([`unread`],
//! [`json_file`], [`toml_file`]).
//!
//! What may be a secret is taken out of a chat's answer here ([`secret`]), and
//! what comes from a file a chat may not see in `commands`. That one goes
//! by paths, so a reader gives them whole: a reason (`why`) that repeats a
//! file's value or rests on it names the file, an instruction file that is
//! read because another names it has that one as its `from`, and a
//! [`Fact`]'s `from` is the file's path and nothing else.
//!
//! [`Fact`]: ahjo_harness_contract::shape::Fact

mod agy;
mod checked;
mod claude;
mod codex;
pub mod commands;
pub mod edit;
mod freehand;
mod front;
mod grok;
mod kept;
mod pi;
pub mod reading;
mod secret;

use ahjo_core::Error;
use ahjo_harness_contract::shape::{
    Basis, HARNESSES, Harness, INVALID, Instruction, Load, Origin, SeenSkill, Shape, Source,
    harness,
};
use ahjo_node_kit::mcp::through_connectors;
use std::collections::{BTreeMap, BTreeSet};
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
    still_unread(&mut shape);
    if through_connectors() {
        secret::hide(&mut shape, harness.edits);
    }
    shape.dir = dir.to_string_lossy().into_owned();
    shape.harness = harness.id.to_owned();
    shape.takes_matcher = harness.edits;
    shape.home_dir = roots.home.dir.to_string_lossy().into_owned();
    Ok(shape)
}

/// A reader gives a file its place in the harness's order and says why it has
/// it. That the file could not be read comes before that.
fn still_unread(shape: &mut Shape) {
    // One that was read has lines, or is empty and is read again for nothing.
    for i in shape.instructions.iter_mut().filter(|i| i.lines == 0) {
        let Err(e) = reading::bytes(Path::new(&i.path)) else {
            continue;
        };
        i.why = Some(match i.why.take() {
            Some(why) if why.starts_with(CANNOT) => why,
            Some(why) => format!("{}; {why}", cannot(&e)),
            None => cannot(&e),
        });
    }
}

/// The note on a file a harness looks for that is there and is neither a file
/// nor a folder: it is passed over, and not in silence.
fn odd(path: &Path) -> Option<String> {
    let kind = std::fs::metadata(path).ok()?.file_type();
    (!kind.is_file() && !kind.is_dir())
        .then(|| unread(path, "an instruction file: it is no regular file"))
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
    let clean = lexical(&path);
    if !clean.is_dir() {
        return Err(Error::new(
            ahjo_harness_contract::shape::NOT_FOUND,
            format!("{} is not a folder", clean.display()),
        ));
    }
    Ok(clean)
}

/// `path` with its `.` and `..` worked out as written, links not followed.
fn lexical(path: &Path) -> PathBuf {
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
    clean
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
        let text = reading::text(&root.join(".git")).ok()?;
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
    if meta.is_dir() {
        return None;
    }
    let read = reading::bytes(path).map(|b| {
        let breaks = b.iter().filter(|&&c| c == b'\n').count();
        (breaks + usize::from(b.last().is_some_and(|&c| c != b'\n'))) as u32
    });
    let why = read.as_ref().err().map(cannot);
    let denied = |e: &std::io::Error| e.kind() == std::io::ErrorKind::PermissionDenied;
    let (load, basis) = if !meta.is_file() {
        // What a harness makes of a pipe or a device is not known here.
        (Load::Off, Some(Basis::Unknown))
    } else if read.as_ref().err().is_some_and(denied) {
        // It runs as the same user, so it cannot read the file either.
        (Load::Off, None)
    } else {
        (load, None)
    };
    Some(Instruction {
        path: shown(path),
        target: target(path).map(|p| shown(&p)),
        origin,
        load,
        bytes: meta.len(),
        lines: read.unwrap_or(0),
        why,
        from: None,
        basis,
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

/// Each file once, under the first name it has: with the home folder shown,
/// the user's settings are also where a project's would be.
pub fn once(files: Vec<Source>) -> Vec<Source> {
    let mut seen = BTreeSet::new();
    let new = |f: &Source| seen.insert(canonical(Path::new(&f.path)));
    let mut files = files;
    files.retain(new);
    files
}

/// The front matter of a `SKILL.md`: its `key: value` lines, a folded or
/// literal block (`>` or `|`) joined into one line.
pub fn front_matter(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut lines = text.trim_start_matches('\u{feff}').lines();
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

/// How every reason begins that a file could not be read here.
const CANNOT: &str = "this node cannot read it";

/// Why a file that is there is shown without what is in it.
fn cannot(why: &std::io::Error) -> String {
    ahjo_core::plain(&format!("{CANNOT}: {why}"))
}

/// A skill whose `SKILL.md` is there and was not read, under its folder's
/// name; none when there is no such file.
fn unread_skill(
    file: &Path,
    origin: Origin,
    name: &str,
    why: &std::io::Error,
) -> Option<SeenSkill> {
    file.exists().then(|| SeenSkill {
        name: name.to_owned(),
        path: shown(file),
        target: file.parent().and_then(target).map(|p| shown(&p)),
        origin,
        load: Load::Off,
        why: Some(cannot(why)),
        basis: Some(Basis::Unknown),
        ..SeenSkill::default()
    })
}

/// Why a skill that is not in the prompt loads later: its user, or whoever
/// may call it, names it.
const BY_NAME: &str = "only when asked for by name";

/// When a skill loads, and why then: one that is `asked` for by name is not
/// in the prompt, and can still be called.
fn when(asked: bool) -> (Load, Option<String>) {
    match asked {
        true => (Load::Later, Some(BY_NAME.to_owned())),
        false => (Load::Start, None),
    }
}

/// Whether it is a skill that is loaded only when asked for by name.
fn waits(skill: &SeenSkill) -> bool {
    skill.load == Load::Later && skill.why.as_ref().is_some_and(|why| why.contains(BY_NAME))
}

/// Whether the front matter keeps the skill for those who ask for it by name:
/// a yes as YAML has it, also with a remark after it.
fn asked(front: &BTreeMap<String, String>) -> bool {
    let Some(said) = front.get(front::ASKED) else {
        return false;
    };
    let remark = said.match_indices('#').map(|(at, _)| &said[..at]);
    let said = remark
        .into_iter()
        .find(|before| before.ends_with([' ', '\t']))
        .unwrap_or(said);
    ["true", "True", "TRUE"].contains(&said.trim().trim_matches(['"', '\'']))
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
            let dir_name = e.file_name().to_string_lossy().into_owned();
            let text = match reading::text(&file) {
                Ok(text) => text,
                Err(why) => {
                    return unread_skill(&file, origin, &format!("{prefix}{dir_name}"), &why);
                }
            };
            let front = front_matter(&text);
            let name = front
                .get("name")
                .filter(|n| !n.is_empty())
                .cloned()
                .unwrap_or(dir_name);
            let (load, why) = when(asked(&front));
            Some(SeenSkill {
                name: format!("{prefix}{name}"),
                description: front.get("description").cloned().unwrap_or_default(),
                path: shown(&file),
                target: target(&e.path()).map(|p| shown(&p)),
                origin,
                load,
                why,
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
/// it: `skills` comes in the harness's order of precedence. One that could
/// not be read takes no name.
pub fn shadow(skills: &mut [SeenSkill]) {
    let mut seen: BTreeMap<String, String> = BTreeMap::new();
    for s in skills.iter_mut() {
        if s.why.as_deref().is_some_and(|w| w.starts_with(CANNOT)) {
            // Its name is its folder's, for want of the one it gives itself.
            continue;
        }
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
    format!("{}{UNREAD}{}", path.display(), ahjo_core::plain(what))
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
/// A file's text: none when it is not there; a note when it is there
/// but cannot be read, so what could not be read is never silent.
pub fn read_text(path: &Path, notes: &mut Vec<String>) -> Option<String> {
    match reading::text(path) {
        Ok(text) => Some(text),
        Err(why) => {
            if path.exists() {
                notes.push(unread(path, &format!("text: {why}")));
            }
            None
        }
    }
}

pub fn json_file(path: &Path, notes: &mut Vec<String>) -> Option<serde_json::Value> {
    let text = read_text(path, notes)?;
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
    let text = read_text(path, notes)?;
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
        reading::text(&path).unwrap_or_default()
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

/// A path with every link on the way to it followed, when it is there.
pub fn canonical(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| path.to_owned())
}

/// `pattern` matches `path` the way ignore files and Pi's settings
/// patterns mean it: `**` crosses folders, `*`, `?` and `[...]` do not,
/// and a backslash takes the next character as written.
pub fn path_glob(pattern: &str, path: &str) -> bool {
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
            [b'\\', c, rest @ ..] => s.first() == Some(c) && go(rest, &s[1..]),
            [b'[', rest @ ..] => {
                if s.is_empty() || s[0] == b'/' {
                    return false;
                }
                let (negated, rest) = match rest {
                    [b'!', r @ ..] | [b'^', r @ ..] => (true, r),
                    _ => (false, rest),
                };
                let Some(end) = rest.iter().position(|&c| c == b']') else {
                    return s[0] == b'[' && go(rest, &s[1..]);
                };
                let class = &rest[..end];
                let mut hit = false;
                let mut i = 0;
                while i < class.len() {
                    if i + 2 < class.len() && class[i + 1] == b'-' {
                        hit |= (class[i]..=class[i + 2]).contains(&s[0]);
                        i += 3;
                    } else {
                        hit |= class[i] == s[0];
                        i += 1;
                    }
                }
                hit != negated && go(&rest[end + 1..], &s[1..])
            }
            [c, rest @ ..] => s.first() == Some(c) && go(rest, &s[1..]),
        }
    }
    go(pattern.as_bytes(), path.as_bytes())
}

/// One line of an ignore file, as Git reads it.
struct IgnoreLine {
    negated: bool,
    dir_only: bool,
    anchored: bool,
    pattern: String,
}

fn ignore_lines(text: &str) -> Vec<IgnoreLine> {
    let mut out = vec![];
    for raw in text.lines() {
        let mut line = raw.trim_end().to_owned();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut negated = false;
        if let Some(rest) = line
            .strip_prefix("\\#")
            .or_else(|| line.strip_prefix("\\!"))
        {
            line = format!("{}{rest}", &line[1..2]);
        } else if let Some(rest) = line.strip_prefix('!') {
            negated = true;
            line = rest.to_owned();
        }
        let dir_only = line.ends_with('/');
        let pattern = line.trim_end_matches('/').to_owned();
        if pattern.is_empty() {
            continue;
        }
        // A slash anywhere but at the end anchors the pattern to the
        // folder the ignore file is in; without one it matches a name
        // at any depth below it.
        let anchored = pattern.contains('/');
        out.push(IgnoreLine {
            negated,
            dir_only,
            anchored,
            pattern: pattern.trim_start_matches('/').to_owned(),
        });
    }
    out
}

impl IgnoreLine {
    fn hits(&self, rel: &str, is_dir: bool) -> bool {
        if self.dir_only && !is_dir {
            return false;
        }
        if self.anchored {
            path_glob(&self.pattern, rel)
        } else {
            let name = rel.rsplit('/').next().unwrap_or(rel);
            path_glob(&self.pattern, name)
        }
    }
}

/// Whether the ignore files leave `path` out, and the file that decided
/// it. `files` is `(the folder a file governs, the ignore file)`, the
/// shallowest first: a deeper file's lines come after a shallower one's,
/// and the last line that matches decides. A folder left out takes
/// everything under it with it, whatever a later line says of a file
/// inside, as Git has it.
pub fn ignored_by(files: &[(PathBuf, PathBuf)], path: &Path, is_dir: bool) -> Option<PathBuf> {
    let read: Vec<(&Path, PathBuf, Vec<IgnoreLine>)> = files
        .iter()
        .filter_map(|(base, file)| {
            let text = reading::text(file).ok()?;
            Some((base.as_path(), file.clone(), ignore_lines(&text)))
        })
        .collect();
    if read.is_empty() {
        return None;
    }
    // Each folder on the way to `path`, then `path` itself: once one is
    // left out, nothing under it is read again.
    let mut prefixes: Vec<PathBuf> = path.ancestors().skip(1).map(Path::to_owned).collect();
    prefixes.reverse();
    prefixes.push(path.to_owned());
    for (i, prefix) in prefixes.iter().enumerate() {
        let prefix_is_dir = i + 1 < prefixes.len() || is_dir;
        let mut decision: Option<(bool, PathBuf)> = None;
        for (base, file, lines) in &read {
            let Ok(rel) = prefix.strip_prefix(base) else {
                continue;
            };
            if rel.as_os_str().is_empty() {
                continue;
            }
            let rel = shown(rel);
            for line in lines {
                if line.hits(&rel, prefix_is_dir) {
                    decision = Some((!line.negated, file.clone()));
                }
            }
        }
        if let Some((true, file)) = decision {
            return Some(file);
        }
    }
    None
}

/// A settings value opened down to its leaves: each dotted key and the
/// value under it. An array and an empty object are leaves.
pub fn leaves(value: &serde_json::Value) -> Vec<(String, serde_json::Value)> {
    fn go(key: String, value: &serde_json::Value, out: &mut Vec<(String, serde_json::Value)>) {
        match value.as_object() {
            Some(map) if !map.is_empty() => {
                for (k, v) in map {
                    let key = if key.is_empty() {
                        k.clone()
                    } else {
                        format!("{key}.{k}")
                    };
                    go(key, v, out);
                }
            }
            _ => out.push((key, value.clone())),
        }
    }
    let mut out = vec![];
    go(String::new(), value, &mut out);
    out
}

/// The files a reader read and what it could not read, kept together so
/// the two cannot part: every read through here lists its file in
/// `files` when it is there, and a file that does not read is noted
/// once, however often it is asked for.
#[derive(Default)]
pub struct Recorder {
    pub files: Vec<Source>,
    pub notes: Vec<String>,
    read: BTreeMap<String, Option<serde_json::Value>>,
}

impl Recorder {
    /// Lists `path` in `files`, once by where it leads. A file that is
    /// not there is listed only when `force` says it is where a new one
    /// would go.
    pub fn record(&mut self, path: &Path, origin: Origin, hooks: bool, force: bool) {
        if !force && !path.is_file() {
            return;
        }
        let key = shown(&canonical(path));
        if let Some(found) = self
            .files
            .iter_mut()
            .find(|f| shown(&canonical(Path::new(&f.path))) == key)
        {
            found.hooks |= hooks;
            found.present = path.is_file();
            return;
        }
        self.files.push(source(path, origin, hooks));
    }

    /// A JSON file as a value, listed and noted as above.
    pub fn json(&mut self, path: &Path, origin: Origin, hooks: bool) -> Option<serde_json::Value> {
        self.record(path, origin, hooks, false);
        let key = format!("json:{}", shown(&canonical(path)));
        if let Some(value) = self.read.get(&key) {
            return value.clone();
        }
        let value = json_file(path, &mut self.notes);
        self.read.insert(key, value.clone());
        value
    }

    /// A JSON file that may hold comments and trailing commas, as
    /// Cursor's `mcp.json` may.
    pub fn jsonc(&mut self, path: &Path, origin: Origin, hooks: bool) -> Option<serde_json::Value> {
        self.record(path, origin, hooks, false);
        let key = format!("jsonc:{}", shown(&canonical(path)));
        if let Some(value) = self.read.get(&key) {
            return value.clone();
        }
        let value = read_text(path, &mut self.notes).and_then(|text| {
            match serde_json::from_str(&strip_jsonc(&text)) {
                Ok(value) => Some(value),
                Err(e) => {
                    self.notes.push(unread(path, &format!("JSON: {e}")));
                    None
                }
            }
        });
        self.read.insert(key, value.clone());
        value
    }

    /// A TOML file as JSON, listed and noted as above.
    pub fn toml(&mut self, path: &Path, origin: Origin, hooks: bool) -> Option<serde_json::Value> {
        self.record(path, origin, hooks, false);
        let key = format!("toml:{}", shown(&canonical(path)));
        if let Some(value) = self.read.get(&key) {
            return value.clone();
        }
        let value = toml_file(path, &mut self.notes);
        self.read.insert(key, value.clone());
        value
    }

    /// A file's text, listed as above.
    pub fn text(&mut self, path: &Path, origin: Origin, hooks: bool) -> Option<String> {
        self.record(path, origin, hooks, false);
        read_text(path, &mut self.notes)
    }
}

/// JSON with comments and trailing commas, as plain JSON: what is inside
/// a string is left as it is.
fn strip_jsonc(text: &str) -> String {
    let bytes: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    let mut in_string = false;
    while i < bytes.len() {
        let c = bytes[i];
        if in_string {
            out.push(c);
            if c == '\\' && i + 1 < bytes.len() {
                out.push(bytes[i + 1]);
                i += 1;
            } else if c == '"' {
                in_string = false;
            }
            i += 1;
            continue;
        }
        match c {
            '"' => {
                in_string = true;
                out.push(c);
                i += 1;
            }
            '/' if bytes.get(i + 1) == Some(&'/') => {
                while i < bytes.len() && bytes[i] != '\n' {
                    i += 1;
                }
            }
            '/' if bytes.get(i + 1) == Some(&'*') => {
                i += 2;
                while i + 1 < bytes.len() && !(bytes[i] == '*' && bytes[i + 1] == '/') {
                    i += 1;
                }
                i = (i + 2).min(bytes.len());
            }
            ',' => {
                // A comma before a closing bracket is trailing, with
                // only whitespace and comments between.
                let mut j = i + 1;
                loop {
                    while j < bytes.len() && bytes[j].is_whitespace() {
                        j += 1;
                    }
                    if bytes.get(j) == Some(&'/') && bytes.get(j + 1) == Some(&'/') {
                        while j < bytes.len() && bytes[j] != '\n' {
                            j += 1;
                        }
                    } else if bytes.get(j) == Some(&'/') && bytes.get(j + 1) == Some(&'*') {
                        j += 2;
                        while j + 1 < bytes.len() && !(bytes[j] == '*' && bytes[j + 1] == '/') {
                            j += 1;
                        }
                        j = (j + 2).min(bytes.len());
                    } else {
                        break;
                    }
                }
                if !matches!(bytes.get(j), Some('}') | Some(']')) {
                    out.push(c);
                }
                i += 1;
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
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

    #[test]
    fn a_skill_waits_to_be_asked_for_on_a_yes_of_yaml() {
        for (text, waits) in [
            ("true", true),
            ("True", true),
            ("TRUE", true),
            ("true # mine", true),
            ("true\t# mine", true),
            ("\"true\" # mine", true),
            ("true#mine", false),
            ("false # not true", false),
            ("tRue", false),
            ("", false),
        ] {
            let front = front_matter(&format!("---\ndisable-model-invocation: {text}\n---\n"));
            assert_eq!(asked(&front), waits, "{text}");
        }
    }

    #[test]
    fn ignore_lines_anchor_and_take_folders_with_them() {
        let dir = std::env::temp_dir().join(format!("ahjo-ignore-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("gen/in")).unwrap();
        std::fs::create_dir_all(dir.join("sub")).unwrap();
        std::fs::write(
            dir.join(".gitignore"),
            "gen/\n/AGENTS.md\n*.local.md\n!keep.local.md\n",
        )
        .unwrap();
        let files = vec![(dir.clone(), dir.join(".gitignore"))];
        let left_out = |rel: &str| ignored_by(&files, &dir.join(rel), false).is_some();
        assert!(
            left_out("gen/in/AGENTS.md"),
            "a folder pattern takes its files"
        );
        assert!(left_out("AGENTS.md"));
        assert!(
            !left_out("sub/AGENTS.md"),
            "an anchored pattern stays at the root"
        );
        assert!(left_out("sub/x.local.md"));
        assert!(!left_out("sub/keep.local.md"), "a later line takes it back");
        // A file inside a folder left out stays out, negation or not.
        std::fs::write(dir.join(".gitignore"), "gen/\n!gen/in/AGENTS.md\n").unwrap();
        assert!(left_out("gen/in/AGENTS.md"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn jsonc_comments_and_trailing_commas_read_as_json() {
        let text = r#"{"a": "http://x", /* gone */ "b": [1, 2, // two
        ],}"#;
        let value: serde_json::Value = serde_json::from_str(&strip_jsonc(text)).unwrap();
        assert_eq!(value["a"], "http://x");
        assert_eq!(value["b"][1], 2);
        let text = r#"{"a": 1, /* gone */}"#;
        let value: serde_json::Value = serde_json::from_str(&strip_jsonc(text)).unwrap();
        assert_eq!(value["a"], 1);
    }
}
