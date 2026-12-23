//! What Antigravity's `agy` reads, version 1.6.2. What is `Observed` here
//! was seen in runs of it from made-up homes and projects (`agy -p`): its
//! first request, sent to a server that only wrote it down, and which hooks
//! and servers it started. What is `Inferred` is in its documentation
//! (antigravity.google/docs) or its changelog.
//!
//! Its folders: `~/.gemini` with `config` in it, which every Antigravity
//! product shares, and `antigravity-cli` for `agy` alone (`--app_data_dir`
//! names another). In a project: `.agents`, or by its older names `.agent`,
//! `_agent` and `_agents`, in every folder from the root of the repository
//! (none: the folder alone) down to the folder. A project's skills, rules,
//! hooks and servers do not count when a link leads out of the repository;
//! its `AGENTS.md` and `GEMINI.md` do.
//!
//! Rules: the user's `AGENTS.md` and `GEMINI.md`; then, the fewer folders
//! deep the earlier, `AGENTS.md` and `GEMINI.md` of each folder and its
//! `.agents`, and the files right in a `rules` folder that say in their
//! front matter when they load (`trigger`). One file under two names counts
//! once. Each is cut at 24,000 bytes, what it imports (`@[label](path)`, one
//! level) included, and all together at 60,000: the largest are then only
//! named.
//!
//! Skills: `agy`'s own and `~/.gemini/skills`, the project's by path, the
//! shared ones, `~/.agents/skills`; the first of a name is used, except that
//! a plugin's stands beside it. One that waits to be asked for keeps its
//! name from the others. A rule or skill whose front matter `agy` cannot
//! read is passed by.
//!
//! Hooks have names, and one that is switched off by name anywhere is off
//! everywhere. One entry that makes no sense takes its whole file with it.
//!
//! A server is started as the first file defines it, the user's before the
//! project's from the root down. Whether the model is told of it says the
//! user's file when it names it, else the project's last that does.
//!
//! `antigravity-cli/hooks.json` and `antigravity-cli/mcp_config.json` are not
//! read: where `config/.migrated` is not there yet, the next start of `agy`
//! moves them over those in `config` and leaves links.
//!
//! Trust (`trustedWorkspaces`) made no difference to any of it under `-p`.
//!
//! Workflows and other slash commands are messages someone sends, and what
//! ships with `agy` is no one's setting: neither is shown.

use super::{
    Roots, ancestors, front_matter, instruction, json_file, shadow, shown, source, target, unread,
};
use ahjo_harness_contract::shape::{
    Basis, Fact, Hook, HookAt, Instruction, Load, Mode, Origin, SeenSkill, Server, Setting, Shape,
    events,
};
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const SOURCE: &str = "agy 1.6.2";
/// The names of a project's folder for `agy`, in the order they are read.
const FOLDERS: &[&str] = &[".agent", ".agents", "_agent", "_agents"];
/// Where a plugin's manifest may be.
const MANIFESTS: &[&str] = &[
    "plugin.json",
    ".antigravity-plugin/plugin.json",
    ".gemini-plugin/plugin.json",
];
/// Why a skill that has to be asked for is off; it keeps its name all the
/// same.
const BY_NAME: &str = "only when asked for by name";
/// The bytes of a rule that are used, and those of all of them together.
const CUT: usize = 24_000;
const BUDGET: usize = 60_000;
/// A hook's time limit in seconds, when it sets none.
const TIMEOUT: u64 = 30;
/// The events whose hooks are in groups with a matcher.
const MATCHED: &[&str] = &["PreToolUse", "PostToolUse"];

/// The settings that reach a session, those of the screen left out.
const SETTINGS: &[&str] = &[
    "model",
    "modelProvider",
    "customModelsConfig",
    "orchestrator",
    "agentMode",
    "toolPermission",
    "permissions",
    "artifactReviewPolicy",
    "allowNonWorkspaceAccess",
    "enableTerminalSandbox",
    "sandboxProxy",
    "sharedServer",
    "disableSlashCommands",
    "gcp",
    "trustedWorkspaces",
    "hooks",
    "mcpServers",
];

/// A folder that brings rules, skills, hooks and servers, as the user's
/// own, a project's `.agents` and a plugin's do.
struct Folder {
    path: PathBuf,
    origin: Origin,
    /// What its links may not lead out of.
    bound: Option<PathBuf>,
}

impl Folder {
    /// Whether `path`, one of its files, is where its links may lead.
    fn holds(&self, path: &Path) -> bool {
        inside(self.bound.as_deref(), path)
    }
}

struct Plugin {
    folder: Folder,
    /// The name of its folder, which is what it is known by.
    name: String,
    /// The folders of its skills.
    skills: Vec<PathBuf>,
    /// Why it is off.
    off: Option<String>,
}

struct Reader<'a> {
    home: &'a Path,
    /// `~/.gemini/config`.
    shared: Folder,
    /// `~/.gemini/antigravity-cli`.
    own: Folder,
    /// From the root of the repository down to the folder.
    levels: Vec<PathBuf>,
    /// The project's folders for `agy`, the root's first.
    project: Vec<Folder>,
    plugins: Vec<Plugin>,
    shape: Shape,
}

pub fn read(roots: &Roots, dir: &Path) -> Shape {
    let home = roots.home.dir.as_path();
    let gemini = home.join(".gemini");
    // It goes by where the folder really is.
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_owned());
    let root = repository(&dir);
    let bound = root.clone().unwrap_or_else(|| dir.clone());
    let levels: Vec<PathBuf> = ancestors(&dir)
        .into_iter()
        .filter(|level| level.starts_with(&bound))
        .collect();
    let user = |path: PathBuf| Folder {
        path,
        origin: Origin::User,
        bound: None,
    };
    let mut reader = Reader {
        home,
        shared: user(gemini.join("config")),
        own: user(gemini.join("antigravity-cli")),
        project: levels
            .iter()
            .flat_map(|level| FOLDERS.iter().map(|name| level.join(name)))
            .filter(|path| path.is_dir() && inside(Some(&bound), path))
            .map(|path| Folder {
                path,
                origin: Origin::Project,
                bound: Some(bound.clone()),
            })
            .collect(),
        levels,
        plugins: vec![],
        shape: Shape {
            root: root.as_deref().map(shown),
            ..Shape::default()
        },
    };
    reader.plugins();
    reader.rules(&bound);
    reader.skills();
    reader.hooks();
    reader.servers();
    let settings = reader.settings(&roots.etc);
    reader.facts(&settings, &dir);
    reader.elsewhere(&bound);
    reader.shape
}

/// The root of the repository `dir` is in: the nearest folder with a `.git`
/// file, a `.git` folder that is a repository, or Jujutsu's `.jj`.
fn repository(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .find(|d| {
            let git = d.join(".git");
            git.is_file() || git.join("HEAD").is_file() || d.join(".jj").is_dir()
        })
        .map(Path::to_owned)
}

/// Whether `path` is there and leads nowhere outside `bound`.
fn inside(bound: Option<&Path>, path: &Path) -> bool {
    bound.is_none_or(|bound| {
        path.canonicalize()
            .is_ok_and(|real| real.starts_with(bound))
    })
}

/// What is in `folder`, by name.
fn entries(folder: &Path) -> Vec<PathBuf> {
    let read = std::fs::read_dir(folder);
    let mut all: Vec<PathBuf> = read
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .collect();
    all.sort();
    all
}

fn name_of(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// What the front matter of a skill or, with these `globs`, of a rule says;
/// none when there is none or `agy` cannot read it.
fn front(text: &str, globs: &[&str]) -> Option<BTreeMap<String, String>> {
    let text = text.trim_start_matches('\u{feff}').trim_start();
    let mut lines = text.lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let lines: Vec<&str> = lines.collect();
    let end = lines.iter().position(|line| line.trim_end() == "---")?;
    readable(&lines[..end], globs).then(|| front_matter(text))
}

/// Whether `agy` can read these lines of front matter: they are YAML, or are
/// not only for a colon in the one line of a description or for what a glob
/// opens with. Tables and lists are looked into only where they may not be.
fn readable(lines: &[&str], globs: &[&str]) -> bool {
    let deeper = |line: &str| line.trim().is_empty() || line.starts_with([' ', '\t']);
    let mut keys = BTreeSet::new();
    let mut at = 0;
    while let Some(line) = lines.get(at) {
        at += 1;
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let parts = line.split_once(": ").or_else(|| line.split_once(":\t"));
        let last = || line.trim_end().strip_suffix(':').map(|key| (key, ""));
        let Some((key, value)) = parts.or_else(last) else {
            return false;
        };
        let value = value.trim();
        let mut below = vec![];
        while let Some(line) = lines
            .get(at)
            .filter(|line| deeper(line) || value.is_empty() && line.starts_with("- "))
        {
            below.push(line.trim());
            at += 1;
        }
        below.retain(|line| !line.is_empty());
        if deeper(key) || !keys.insert(key) {
            return false;
        }
        let glob = globs.contains(&key);
        let good = if glob && !value.starts_with(['[', '{', '"', '\'']) && !value.is_empty() {
            below.is_empty() && !paired(value)
        } else {
            sensible(key, value, &below, glob)
        };
        if !good {
            return false;
        }
    }
    true
}

/// Whether plain text would be a key and its value to YAML.
fn paired(text: &str) -> bool {
    text.contains(": ") || text.ends_with(':')
}

/// Whether `value` and the lines `below` it can be the value of `key`, which
/// is `text` when it may be no list and no table.
fn sensible(key: &str, value: &str, below: &[&str], text: bool) -> bool {
    let text = text || ["name", "description"].contains(&key);
    let over = |rest: &str| rest.trim().is_empty() || rest.trim_start().starts_with('#');
    let whole = format!("{value} {}", below.join(" "));
    let mut rest = value.chars();
    match rest.next() {
        None => !text || !below.iter().any(|x| x.starts_with("- ") || paired(x)),
        Some(quote @ ('"' | '\'')) => closed(&whole, quote).is_some_and(over),
        Some('[' | '{') => !text && closed(&whole, ']').is_some_and(over),
        Some('|' | '>') => {
            rest.take_while(|c| *c != ' ')
                .all(|c| c.is_ascii_digit() || "+-".contains(c))
                && value.split_once(' ').is_none_or(|(_, rest)| over(rest))
        }
        Some('@' | '`' | '%' | '*' | ',' | ']' | '}') => false,
        Some('-' | '?') if matches!(rest.next(), None | Some(' ')) => false,
        Some(_) => {
            let said = value.split(" #").next().unwrap_or_default().trim_end();
            !below.iter().any(|x| paired(x))
                && (!paired(said) || key == "description" && below.is_empty())
        }
    }
}

/// What follows the text or list that opens `text`, none when it does not
/// end. `end` is its quote, or `]` for a list or table.
fn closed(text: &str, end: char) -> Option<&str> {
    let mut depth = 0;
    let mut quote = None;
    let mut chars = text.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let rest = &text[at + c.len_utf8()..];
        match quote {
            Some('"') if c == '\\' => drop(chars.next()),
            Some('\'') if c == '\'' && rest.starts_with('\'') => drop(chars.next()),
            Some(open) if c == open => {
                if end == open {
                    return Some(rest);
                }
                quote = None;
            }
            Some(_) => {}
            None if c == end && end != ']' || end == ']' && ['"', '\''].contains(&c) => {
                quote = Some(c);
            }
            None if ['[', '{'].contains(&c) => depth += 1,
            None if [']', '}'].contains(&c) => {
                depth -= 1;
                if depth == 0 {
                    return Some(rest);
                }
            }
            None => {}
        }
    }
    None
}

/// A rule's text without the front matter that opens it.
fn body(text: &str) -> &str {
    let Some(rest) = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))
    else {
        return text;
    };
    let mut at = 0;
    for line in rest.split_inclusive('\n') {
        at += line.len();
        if line.trim_end() == "---" {
            return &rest[at..];
        }
    }
    text
}

/// `text` with the files it imports in their place, and those files. What
/// is imported imports nothing, and an address that leads out of `bound` or
/// nowhere stays as it is written.
fn inlined(text: &str, base: &Path, bound: Option<&Path>, home: &Path) -> (String, Vec<PathBuf>) {
    let (mut out, mut files) = (String::new(), vec![]);
    let mut rest = text;
    while let Some(at) = rest.find("@[") {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let written = rest.split_once("](").and_then(|(label, after)| {
            let (to, after) = after.split_once(')')?;
            (!label.contains([']', '\n']) && !to.contains('\n')).then_some((to, after))
        });
        let file = written.and_then(|(to, after)| {
            let to = match to.strip_prefix("~/") {
                Some(rest) => home.join(rest),
                None => base.join(to),
            };
            let to = to.canonicalize().ok().filter(|to| inside(bound, to))?;
            let text = std::fs::read(&to).ok()?;
            Some((to, String::from_utf8_lossy(&text).into_owned(), after))
        });
        match file {
            Some((file, text, after)) => {
                out.push_str(body(&text).trim_end());
                files.push(file);
                rest = after;
            }
            None => {
                out.push_str("@[");
                rest = &rest[2..];
            }
        }
    }
    out.push_str(rest);
    (out, files)
}

/// A rule as it goes into the answer: its bytes that count, and what it
/// imports.
struct Rule {
    item: Instruction,
    size: usize,
    imports: Vec<PathBuf>,
}

impl Rule {
    fn off(&mut self, why: impl Into<String>) {
        self.stands(Load::Off, why);
    }

    fn stands(&mut self, load: Load, why: impl Into<String>) {
        self.item.load = load;
        self.item.why = Some(why.into());
    }
}

/// When the files of a `rules` folder load is in their front matter; the
/// others always do.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Always,
    Listed,
}

impl Reader<'_> {
    fn plugins(&mut self) {
        let file = self.shared.path.join("config.json");
        let said = json_file(&file, &mut self.shape.notes).unwrap_or_default();
        self.shape.files.push(source(&file, Origin::User, false));
        let bases = std::iter::once(&self.shared).chain(&self.project);
        let mut found = vec![];
        for base in bases {
            for path in entries(&base.path.join("plugins")) {
                let mut manifests = MANIFESTS.iter().map(|at| path.join(at));
                let Some(manifest) = manifests.find(|at| at.is_file()) else {
                    continue;
                };
                if !base.holds(&path) {
                    continue;
                }
                let name = name_of(&path);
                let text = json_file(&manifest, &mut self.shape.notes).unwrap_or_default();
                let off = match said["plugins"][&name]["enabled"].as_bool() {
                    Some(true) => None,
                    Some(false) => Some(&file),
                    None => (text["disabled"] == true).then_some(&manifest),
                };
                let mut skills = vec![path.join("skills")];
                for more in text["skills"].as_array().into_iter().flatten() {
                    skills.extend(more.as_str().map(|more| path.join(more)));
                }
                found.push(Plugin {
                    off: off.map(|by| format!("the plugin is switched off in {}", shown(by))),
                    folder: Folder {
                        path,
                        origin: Origin::Plugin,
                        bound: base.bound.clone(),
                    },
                    name,
                    skills,
                });
            }
        }
        self.plugins = found;
    }

    fn rule(&mut self, path: &Path, folder: &Folder, kind: Kind) -> Option<Rule> {
        let mut rule = Rule {
            item: instruction(path, folder.origin, Load::Start)?,
            size: 0,
            imports: vec![],
        };
        rule.item.basis = Some(Basis::Observed);
        let Ok(text) = std::fs::read(path) else {
            self.shape.notes.push(unread(path, "text"));
            rule.item.basis = Some(Basis::Unknown);
            rule.off("this node cannot read it");
            return Some(rule);
        };
        let text = String::from_utf8_lossy(&text).into_owned();
        let mut used = text.as_str();
        if kind == Kind::Listed {
            if !folder.holds(path) {
                rule.off("it leads out of the repository");
                return Some(rule);
            }
            used = body(&text);
            let Some(front) = front(&text, &["globs", "glob"]) else {
                rule.off("it has no front matter that agy can read");
                return Some(rule);
            };
            let said = |key: &str| front.get(key).filter(|value| !value.is_empty());
            match said("trigger").map(String::as_str) {
                Some("always_on") => {}
                Some("model_decision") => {
                    let why =
                        "the model is given its path and description, to open when it applies";
                    rule.stands(Load::Later, why);
                }
                Some("glob") => {
                    rule.item.basis = Some(Basis::Inferred);
                    match said("globs").or_else(|| said("glob")) {
                        Some(globs) => {
                            rule.stands(Load::Later, format!("when the agent touches {globs}"));
                        }
                        None => rule.off("it names no globs, so it never applies"),
                    }
                }
                Some("manual") => rule.off("only when it is mentioned, which agy cannot do"),
                _ => rule.off("its front matter has no trigger that agy knows"),
            }
        }
        if used.trim().is_empty() {
            rule.off("it is empty");
        }
        if rule.item.load == Load::Start {
            let base = path.parent().unwrap_or(path);
            let (text, imports) = inlined(used, base, folder.bound.as_deref(), self.home);
            rule.imports = imports;
            rule.size = text.len().min(CUT);
            if text.len() > CUT {
                rule.item.why = Some("cut after 24,000 bytes".into());
            }
        }
        Some(rule)
    }

    fn rules(&mut self, bound: &Path) {
        let shared = &self.shared.path;
        let gemini = self.home.join(".gemini");
        let user: Vec<PathBuf> = [&gemini, shared]
            .iter()
            .flat_map(|at| [at.join("AGENTS.md"), at.join("GEMINI.md")])
            .collect();
        // The order they are found in, which decides the name of a file that
        // has several; that of plugins among them was not seen.
        let mut found: Vec<(PathBuf, usize, Kind)> = vec![];
        let mut folders = vec![Folder {
            path: shared.clone(),
            origin: Origin::User,
            bound: None,
        }];
        for own in &self.project {
            folders.push(Folder {
                path: own.path.clone(),
                origin: own.origin,
                bound: own.bound.clone(),
            });
        }
        let own = folders.len();
        for plugin in &self.plugins {
            folders.push(Folder {
                path: plugin.folder.path.clone(),
                origin: Origin::Plugin,
                bound: plugin.folder.bound.clone(),
            });
        }
        for (at, folder) in folders.iter().enumerate() {
            for path in entries(&folder.path.join("rules")) {
                if path.extension().is_some_and(|end| end == "md") {
                    let always =
                        at >= own && ["AGENTS.md", "GEMINI.md"].contains(&&*name_of(&path));
                    found.push((path, at, if always { Kind::Always } else { Kind::Listed }));
                }
            }
        }
        let project = folders.len();
        folders.push(Folder {
            path: bound.to_owned(),
            origin: Origin::Project,
            bound: Some(bound.to_owned()),
        });
        for level in self.levels.iter().rev() {
            let inner = self.project.iter().map(|folder| &folder.path);
            for at in std::iter::once(level).chain(inner.filter(|p| p.parent() == Some(level))) {
                for name in ["GEMINI.md", "AGENTS.md"] {
                    found.push((at.join(name), project, Kind::Always));
                }
            }
        }

        let mut out = self.once(
            user.into_iter().map(|path| (path, 0, Kind::Always)),
            &folders,
        );
        let mut rest = self.once(found.into_iter(), &folders);
        for rule in &mut rest {
            let plugin = self.plugins.iter().find(|plugin| {
                plugin.off.is_some() && Path::new(&rule.item.path).starts_with(&plugin.folder.path)
            });
            if let Some(why) = plugin.and_then(|plugin| plugin.off.clone()) {
                rule.off(why);
            }
        }
        rest.sort_by_cached_key(|rule| {
            let path = PathBuf::from(&rule.item.path);
            (path.components().count(), rule.item.path.clone())
        });
        out.append(&mut rest);

        loop {
            let counted = |rule: &&mut Rule| rule.item.load == Load::Start;
            let sum: usize = out.iter_mut().filter(counted).map(|rule| rule.size).sum();
            if sum <= BUDGET {
                break;
            }
            // Of two as large the first goes.
            let largest = out.iter_mut().filter(counted).rev().max_by_key(|r| r.size);
            let Some(largest) = largest else { break };
            largest.stands(
                Load::Later,
                "over the 60,000 bytes that rules share: the model is only given its path",
            );
        }
        for rule in out {
            let (from, load) = (rule.item.path.clone(), rule.item.load);
            self.shape.instructions.push(rule.item);
            if load != Load::Start {
                continue;
            }
            for file in rule.imports {
                if let Some(mut item) = instruction(&file, Origin::Import, load) {
                    item.from = Some(from.clone());
                    item.basis = Some(Basis::Observed);
                    self.shape.instructions.push(item);
                }
            }
        }
    }

    /// The rules among `found` that are there. Of several names for one file
    /// the first is used.
    fn once(
        &mut self,
        found: impl Iterator<Item = (PathBuf, usize, Kind)>,
        folders: &[Folder],
    ) -> Vec<Rule> {
        let mut seen: BTreeMap<PathBuf, String> = BTreeMap::new();
        let mut out = vec![];
        for (path, folder, kind) in found {
            let Some(mut rule) = self.rule(&path, &folders[folder], kind) else {
                continue;
            };
            let real = path.canonicalize().unwrap_or(path);
            match seen.get(&real) {
                Some(first) => rule.off(format!("the same file as {first}")),
                None => {
                    seen.insert(real, rule.item.path.clone());
                }
            }
            out.push(rule);
        }
        out
    }

    fn skills(&mut self) {
        let user = |path: PathBuf| Folder {
            path,
            origin: Origin::User,
            bound: None,
        };
        let gemini = self.home.join(".gemini");
        let mut out = skills_in(&self.own.path.join("skills"), &self.own);
        out.extend(skills_in(&gemini.join("skills"), &user(gemini.clone())));
        let mut project: Vec<SeenSkill> = self
            .project
            .iter()
            .flat_map(|folder| skills_in(&folder.path.join("skills"), folder))
            .collect();
        project.sort_by(|a, b| a.path.cmp(&b.path));
        out.append(&mut project);
        out.extend(skills_in(&self.shared.path.join("skills"), &self.shared));
        let agents = self.home.join(".agents");
        out.extend(skills_in(&agents.join("skills"), &user(agents.clone())));
        // One that is passed by takes no name from another; one that waits to
        // be asked for does.
        let (mut used, mut passed): (Vec<_>, Vec<_>) = out
            .into_iter()
            .partition(|skill| skill.load != Load::Off || skill.why.as_deref() == Some(BY_NAME));
        shadow(&mut used);
        used.append(&mut passed);
        for plugin in &self.plugins {
            for folder in &plugin.skills {
                let mut skills = skills_in(folder, &plugin.folder);
                for skill in skills.iter_mut().filter(|_| plugin.off.is_some()) {
                    (skill.load, skill.why) = (Load::Off, plugin.off.clone());
                }
                used.append(&mut skills);
            }
        }
        self.shape.skills = used;
    }

    fn hooks(&mut self) {
        let mut files = vec![];
        for folder in std::iter::once(&self.shared).chain(&self.project) {
            files.push((folder, None));
        }
        for plugin in &self.plugins {
            files.push((&plugin.folder, plugin.off.clone()));
        }
        let mut read: Vec<HookFile> = vec![];
        for (folder, off) in files {
            let path = folder.path.join("hooks.json");
            if folder.origin == Origin::User || path.is_file() {
                self.shape.files.push(source(&path, folder.origin, true));
            }
            let mut why = off;
            if path.is_file() && !folder.holds(&path) {
                why = Some("the file leads out of the repository".into());
            }
            let Some(Value::Object(names)) = json_file(&path, &mut self.shape.notes) else {
                continue;
            };
            if why.is_none() && !sound(&names) {
                why = Some("agy passes the whole file by: an entry in it is not a hook".into());
            }
            read.push(HookFile {
                path: shown(&path),
                origin: folder.origin,
                names,
                off: why,
            });
        }
        let mut switched: BTreeMap<&str, &str> = BTreeMap::new();
        for file in read.iter().filter(|file| file.off.is_none()) {
            for (name, hook) in &file.names {
                if hook["enabled"] == false {
                    switched.entry(name).or_insert(&file.path);
                }
            }
        }
        for file in &read {
            for (name, hook) in &file.names {
                let by = switched.get(name.as_str());
                let why = file
                    .off
                    .clone()
                    .or_else(|| by.map(|by| format!("{name} is switched off in {by}")));
                self.shape.hooks.extend(file.hooks(name, hook, &why));
            }
        }
    }

    fn servers(&mut self) {
        // The order they are read in.
        let mut files = vec![(&self.shared, String::new(), None)];
        files.extend(self.project.iter().map(|f| (f, String::new(), None)));
        for plugin in &self.plugins {
            files.push((
                &plugin.folder,
                format!("{}_", plugin.name),
                plugin.off.clone(),
            ));
        }
        let mut out: Vec<Server> = vec![];
        // Of each name, the file that says whether the model is told of it, and
        // whether it is off there: the user's, else the project's last.
        let mut last: BTreeMap<String, (String, bool)> = BTreeMap::new();
        let mut users = BTreeSet::new();
        for (folder, prefix, off) in files {
            let path = folder.path.join("mcp_config.json");
            if folder.origin == Origin::User || path.is_file() {
                self.shape.files.push(source(&path, folder.origin, false));
            }
            let mut off = off;
            if path.is_file() && !folder.holds(&path) {
                off = Some("the file leads out of the repository".into());
            }
            let value = commented(&path, &mut self.shape.notes).unwrap_or_default();
            for (name, v) in value["mcpServers"].as_object().into_iter().flatten() {
                let name = format!("{prefix}{name}");
                let said = |key: &str| v[key].as_str().filter(|text| !text.is_empty());
                let address = said("serverUrl").or_else(|| said("url"));
                let mut why = off.clone();
                if why.is_none() && address.is_none() && said("command").is_none() {
                    why = Some("it has neither a command nor a url".into());
                }
                if why.is_none() {
                    if !users.contains(&name) {
                        last.insert(name.clone(), (shown(&path), v["disabled"] == true));
                    }
                    if folder.origin == Origin::User && prefix.is_empty() {
                        users.insert(name.clone());
                    }
                    let first = out.iter().find(|s| s.name == name && s.on);
                    why = first.map(|s| format!("{} has one of the same name", s.file));
                }
                out.push(Server {
                    name,
                    run: match address {
                        Some(address) => address.to_owned(),
                        None => super::claude::server_run(v),
                    },
                    file: shown(&path),
                    origin: folder.origin,
                    on: why.is_none(),
                    why,
                    // No server with an address was run.
                    basis: Some(if address.is_some() {
                        Basis::Inferred
                    } else {
                        Basis::Observed
                    }),
                    modes: vec![],
                });
            }
        }
        for server in out.iter_mut().filter(|server| server.on) {
            if let Some((file, true)) = last.get(&server.name) {
                server.on = false;
                server.why = Some(format!(
                    "disabled in {file}: the model is not told of it, though agy starts it"
                ));
            }
        }
        self.shape.servers = out;
    }

    /// The settings, and `agy`'s own file of them for the facts.
    fn settings(&mut self, etc: &Path) -> Value {
        let file = self.own.path.join("settings.json");
        let admin = etc.join("antigravity").join("admin_settings.json");
        let shared = self.shared.path.join("config.json");
        self.shape.files.push(source(&file, Origin::User, false));
        if admin.is_file() {
            self.shape
                .files
                .push(source(&admin, Origin::Managed, false));
        }
        let own = json_file(&file, &mut self.shape.notes).unwrap_or_default();
        let managed = json_file(&admin, &mut self.shape.notes).unwrap_or_default();
        // It was read for the plugins, where a note says if it does not read.
        let switches = json_file(&shared, &mut vec![]).unwrap_or_default();
        let mut out = vec![];
        let mut add = |value: &Value, file: &Path, origin, all: bool| {
            for (key, value) in value.as_object().into_iter().flatten() {
                if !all && !SETTINGS.contains(&key.as_str()) {
                    continue;
                }
                let why = ["hooks", "mcpServers"]
                    .contains(&key.as_str())
                    .then(|| "agy does not read it here".to_owned());
                let one = |key: String, value: &Value| Setting {
                    key,
                    value: value.clone(),
                    file: shown(file),
                    origin,
                    basis: Some(if why.is_some() {
                        Basis::Observed
                    } else {
                        Basis::Inferred
                    }),
                    why: why.clone(),
                    ..Setting::default()
                };
                match value.as_object() {
                    Some(inner) if !inner.is_empty() => {
                        out.extend(inner.iter().map(|(k, x)| one(format!("{key}.{k}"), x)));
                    }
                    _ => out.push(one(key.clone(), value)),
                }
            }
        };
        add(&managed, &admin, Origin::Managed, true);
        add(&own, &file, Origin::User, false);
        add(&switches, &shared, Origin::User, true);
        self.shape.settings = out;
        own
    }

    fn facts(&mut self, settings: &Value, dir: &Path) {
        let file = self.own.path.join("settings.json");
        let from = if file.is_file() {
            shown(&file)
        } else {
            SOURCE.to_owned()
        };
        let mut add = |about: &str, value: Option<&str>, basis, from: &str, why: &str, modes| {
            self.shape.facts.push(Fact {
                about: about.into(),
                value: value.map(str::to_owned),
                basis,
                from: from.into(),
                why: (!why.is_empty()).then(|| why.to_owned()),
                modes,
            });
        };
        let model = settings["model"].as_str().filter(|label| !label.is_empty());
        match model {
            Some(model) => add(
                "model",
                Some(model),
                Basis::Observed,
                &from,
                "agy takes a model of its own choice when it does not know this label",
                vec![],
            ),
            None => add(
                "model",
                None,
                Basis::Unknown,
                &from,
                "no file names one, so agy chooses",
                vec![],
            ),
        }
        add(
            "profile",
            Some("antigravity-cli"),
            Basis::Observed,
            "agy 1.6.2, --app_data_dir",
            "the folder in ~/.gemini that agy's own settings and skills are read from; an account \
             that has a folder of its own gives agy those in it instead",
            vec![],
        );

        let list = settings["trustedWorkspaces"].as_array();
        let trusted: Vec<&Path> = list
            .into_iter()
            .flatten()
            .filter_map(|folder| folder.as_str().map(Path::new))
            .collect();
        let without = "agy -p uses the project's rules, skills, hooks and servers without asking";
        add(
            "trust",
            Some("not needed"),
            Basis::Observed,
            "agy 1.6.2, -p",
            without,
            vec![Mode::Headless],
        );
        let asked = vec![Mode::Interactive];
        if trusted.contains(&dir) {
            let why = "trustedWorkspaces names this folder";
            add("trust", Some("trusted"), Basis::Inferred, &from, why, asked);
        } else if trusted.iter().any(|folder| dir.starts_with(folder)) {
            let why = "trustedWorkspaces names a folder above this one, and whether that counts \
                       is not documented";
            add("trust", None, Basis::Unknown, &from, why, asked);
        } else {
            let why = "agy asks at the start, and ends when the answer is no";
            let value = Some("not decided");
            add("trust", value, Basis::Inferred, &from, why, asked);
        }
        add(
            "trust",
            Some("trusted"),
            Basis::Inferred,
            "Ahjo's relays",
            "a relay's seat answers yes to the question",
            vec![Mode::Relay],
        );
        add(
            "mcp",
            Some("tools and resources"),
            Basis::Observed,
            SOURCE,
            "the model is told the names of each server's tools and reads what they do from a \
             file; it calls them, and reads resources, with tools of agy's own",
            vec![],
        );
        add(
            "override",
            None,
            Basis::Unknown,
            "agy 1.6.2, --help",
            "--model, --effort and --settings go before the file",
            vec![],
        );
        add(
            "mode",
            None,
            Basis::Unknown,
            SOURCE,
            "only agy -p was run: in a terminal, in a relay's seat and under agy acp the same \
             files are read by its documentation",
            vec![Mode::Interactive, Mode::Relay],
        );
    }

    /// Files that count for nothing though they look like it, and those that
    /// name more rules, skills and plugins, which are not read here.
    fn elsewhere(&mut self, bound: &Path) {
        let moved = self.shared.path.join(".migrated").exists();
        for name in ["hooks.json", "mcp_config.json"] {
            let (old, new) = (self.own.path.join(name), self.shared.path.join(name));
            let linked = old.canonicalize().ok() == new.canonicalize().ok();
            if !old.is_file() || linked {
                continue;
            }
            let (old, new) = (shown(&old), shown(&self.shared.path));
            self.shape.notes.push(if moved {
                format!("{old} is not read: agy reads the one in {new}")
            } else {
                format!("{old} takes the place of the one in {new} when agy next starts, which is not shown here")
            });
        }
        for folder in std::iter::once(&self.shared).chain(&self.project) {
            for what in ["rules", "skills", "plugins"] {
                let file = folder.path.join(format!("{what}.json"));
                if file.is_file() {
                    self.shape.notes.push(format!(
                        "{} can add {what} and leave some out, which is not shown here",
                        shown(&file)
                    ));
                }
            }
        }
        let personal = bound.join(".gemini").join("config.json");
        if personal.is_file() {
            self.shape.notes.push(format!(
                "{} can name a folder of the user's own in the project, which is not shown here",
                shown(&personal)
            ));
        }
        let projects = self.shared.path.join("projects");
        if projects.is_dir() {
            self.shape.notes.push(format!(
                "What was allowed for one project is in {}, which is not shown here",
                shown(&projects)
            ));
        }
    }
}

/// The skills right in `folder`, by path.
fn skills_in(folder: &Path, of: &Folder) -> Vec<SeenSkill> {
    let one = |entry: PathBuf| {
        let file = entry.join("SKILL.md");
        let text = std::fs::read(&file).ok()?;
        let front = front(&String::from_utf8_lossy(&text), &[]);
        let said = |key: &str| front.as_ref()?.get(key).filter(|v| !v.is_empty()).cloned();
        let asked = said("disable-model-invocation").unwrap_or_default();
        let why = if !of.holds(&file) {
            Some("it leads out of the repository")
        } else if front.is_none() {
            Some("it has no front matter that agy can read, so agy passes it by")
        } else {
            let yes = ["true", "yes"].contains(&asked.to_lowercase().as_str());
            yes.then_some(BY_NAME)
        };
        Some(SeenSkill {
            name: said("name").unwrap_or_else(|| name_of(&entry)),
            description: said("description").unwrap_or_default(),
            path: shown(&file),
            target: target(&entry).map(|path| shown(&path)),
            origin: of.origin,
            load: if why.is_some() {
                Load::Off
            } else {
                Load::Start
            },
            why: why.map(str::to_owned),
            basis: Some(Basis::Observed),
            modes: vec![],
        })
    };
    entries(folder).into_iter().filter_map(one).collect()
}

/// A `hooks.json`: hooks by name.
struct HookFile {
    path: String,
    origin: Origin,
    names: Map<String, Value>,
    /// Why none of it runs.
    off: Option<String>,
}

/// Whether `agy` takes a file of these hooks at all.
fn sound(names: &Map<String, Value>) -> bool {
    let handler = |v: &Value| {
        let kind = v["type"].as_str().unwrap_or("command");
        let command = v["command"].as_str().is_some_and(|text| !text.is_empty());
        let limit = v["timeout"].is_null() || v["timeout"].is_number();
        limit && (kind == "prompt" || kind == "command" && command)
    };
    names.values().all(|hook| {
        events("agy").iter().all(|event| match &hook[*event] {
            Value::Null => true,
            Value::Array(entries) if MATCHED.contains(event) => entries.iter().all(|group| {
                let inner = group["hooks"].as_array();
                inner.into_iter().flatten().all(handler)
            }),
            Value::Array(entries) => entries.iter().all(handler),
            _ => false,
        })
    })
}

impl HookFile {
    /// The hooks under `name`; `off` says why none of them runs.
    fn hooks(&self, name: &str, hook: &Value, off: &Option<String>) -> Vec<Hook> {
        let known = events("agy");
        let mut out = vec![];
        for (event, entries) in hook.as_object().into_iter().flatten() {
            if event == "enabled" {
                continue;
            }
            let matched = MATCHED.contains(&event.as_str());
            for (group, entry) in entries.as_array().into_iter().flatten().enumerate() {
                let inner = entry["hooks"].as_array().filter(|_| matched);
                let one = std::slice::from_ref(entry);
                for (index, v) in inner.map_or(one, Vec::as_slice).iter().enumerate() {
                    let kind = v["type"].as_str().unwrap_or("command");
                    let run = v["command"].as_str().or_else(|| v["prompt"].as_str());
                    let mut basis = Basis::Observed;
                    let note = if off.is_some() {
                        off.clone()
                    } else if !known.contains(&event.as_str()) {
                        Some("Antigravity has no such event".into())
                    } else if matched && inner.is_none() {
                        Some("it runs only inside a group with a matcher".into())
                    } else if kind == "prompt" {
                        basis = Basis::Unknown;
                        Some("agy takes it, and no run showed what it does".into())
                    } else {
                        None
                    };
                    let place = if matched { (group, index) } else { (0, group) };
                    out.push(Hook {
                        event: event.clone(),
                        matcher: entry["matcher"]
                            .as_str()
                            .filter(|_| matched)
                            .map(Into::into),
                        kind: kind.into(),
                        run: run.unwrap_or_default().into(),
                        timeout: Some(v["timeout"].as_u64().unwrap_or(TIMEOUT)),
                        file: self.path.clone(),
                        origin: self.origin,
                        on: note.is_none(),
                        note,
                        at: HookAt {
                            event: event.clone(),
                            group: place.0,
                            index: place.1,
                            name: Some(name.into()),
                            ..HookAt::default()
                        },
                        basis: Some(basis),
                        ..Hook::default()
                    });
                }
            }
        }
        out
    }
}

/// A JSON file that may have comments and a comma after the last entry, as
/// `agy` takes its servers' files, and no other.
fn commented(path: &Path, notes: &mut Vec<String>) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    match serde_json::from_str(&plain(&text)) {
        Ok(value) => Some(value),
        Err(e) => {
            notes.push(unread(path, &format!("JSON: {e}")));
            None
        }
    }
}

/// `text` with spaces for its comments and for a comma before a bracket
/// that closes, so that lines and columns stay.
fn plain(text: &str) -> String {
    let mut out: Vec<char> = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut comma = None;
    while let Some(c) = chars.next() {
        match (c, chars.peek()) {
            ('"', _) => {
                comma = None;
                out.push(c);
                while let Some(c) = chars.next() {
                    out.push(c);
                    match c {
                        '\\' => out.extend(chars.next()),
                        '"' => break,
                        _ => {}
                    }
                }
            }
            ('/', Some('/')) => {
                out.push(' ');
                while let Some(c) = chars.next_if(|c| *c != '\n') {
                    out.push(if c == '\r' { c } else { ' ' });
                }
            }
            ('/', Some('*')) => {
                chars.next();
                out.extend([' ', ' ']);
                let mut before = ' ';
                for c in chars.by_ref() {
                    out.push(if c == '\n' { c } else { ' ' });
                    if before == '*' && c == '/' {
                        break;
                    }
                    before = c;
                }
            }
            (',', _) => {
                comma = Some(out.len());
                out.push(c);
            }
            ('}' | ']', _) => {
                if let Some(at) = comma.take() {
                    out[at] = ' ';
                }
                out.push(c);
            }
            _ => {
                if !c.is_whitespace() {
                    comma = None;
                }
                out.push(c);
            }
        }
    }
    out.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_and_last_commas_go_and_texts_stay() {
        let text = "// a\n{\"a\": [1, /* , */ 2,], \"b\": \"//,]\\\"\",}";
        let value: Value = serde_json::from_str(&plain(text)).unwrap();
        assert_eq!(value, serde_json::json!({"a": [1, 2], "b": "//,]\""}));
        assert_eq!(plain(text).len(), text.len());
    }

    /// Each was put in a skill and a rule and `agy` run with them.
    #[test]
    fn front_matter_reads_as_agy_reads_it() {
        let read = |text: &str, globs: &[&str]| {
            front(&format!("---\nx: y\n{text}\n---\nBody.\n"), globs).is_some()
        };
        for good in [
            "description: Use it when: a, b",
            "description: ab:",
            "description: it's \"a\" b #c",
            "description: \"a\n  b\" # c",
            "description:\n  a b",
            "description: >-\n  a: b",
            "description: a\n  b",
            "description: a\n\nmetadata:\n  a: b",
            "allowed-tools: Read, Bash(git:*)",
            "allowed-tools:\n- Read",
            "argument-hint: [a, \"]\"]",
            "# a\ndescription:\ta",
        ] {
            assert!(read(good, &[]) && read(good, &["globs"]), "{good}");
        }
        for bad in [
            "description: \"a\" b",
            "description: 'a",
            "description: [a]",
            "description: **a** b",
            "description: `a`",
            "description: - a",
            "description: > a",
            "description: a: b\n  c",
            "description: a\n  b: c",
            "description:\n  - a",
            "description: a\ndescription: b",
            "description:a",
            "name: a: b",
            "argument-hint: [a] [b]",
            "other: @a",
        ] {
            assert!(!read(bad, &[]) && !read(bad, &["globs"]), "{bad}");
        }
        assert!(read("globs: **/*.ts, *.js", &["globs"]) && !read("globs: *.ts", &[]));
        assert!(!read("globs: [\"*.ts\"]", &["globs"]) && read("globs: [\"*.ts\"]", &[]));
        assert!(front("\u{feff}\n---\n---\nBody.\n", &[]).is_some());
        assert!(front("---\ndescription: a\n", &[]).is_none());
    }

    #[test]
    fn an_entry_that_is_no_hook_spoils_its_file() {
        let good = |entry: Value| {
            let names = serde_json::json!({"a": {"SessionStart": [entry]}});
            sound(names.as_object().unwrap())
        };
        assert!(good(serde_json::json!({"command": "x"})));
        assert!(good(
            serde_json::json!({"type": "command", "command": "x", "matcher": "*"})
        ));
        for entry in [
            serde_json::json!({"type": "command"}),
            serde_json::json!({"matcher": "*", "hooks": [{"command": "x"}]}),
            serde_json::json!({"type": "http", "command": "x"}),
            serde_json::json!({"command": "x", "timeout": "5"}),
        ] {
            assert!(!good(entry.clone()), "{entry}");
        }
    }
}
