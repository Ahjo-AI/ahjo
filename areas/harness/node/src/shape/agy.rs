//! What Antigravity's `agy` reads, version 1.6.3. What is `Observed` here
//! was seen in runs of it from made-up homes and projects (`agy -p`): its
//! first request, sent to a server that only wrote it down, and which hooks
//! and servers it started. What is `Inferred` is in its documentation
//! (antigravity.google/docs) or its changelog.
//!
//! Its folders: `~/.gemini` with `config` in it, which every Antigravity
//! product shares, and `antigravity-cli` for `agy` alone (`--app_data_dir`
//! names another). In a project: `.agents`, or by its older names `.agent`,
//! `_agent` and `_agents`, in every folder from the root of the repository
//! (none: the folder alone) down to the folder. The root is looked for in the
//! folder and the 19 above it. A project's skills, rules, hooks and servers
//! do not count when a link leads out of the repository; its `AGENTS.md` and
//! `GEMINI.md` do.
//!
//! Rules: the user's `AGENTS.md` and `GEMINI.md`; the `rules` folders of the
//! user's plugins, then of the project's from the root down; then, the fewer
//! folders deep the earlier, `AGENTS.md` and `GEMINI.md` of each folder and
//! its `.agents`, and the files right in another `rules` folder. A file in a
//! `rules` folder says in its front matter when it loads (`trigger`), a
//! plugin's `AGENTS.md` and `GEMINI.md` always do. Each is cut at 24,000 bytes,
//! what it imports (`@[label](path)`, one level) included, and all together,
//! with a line break between two, at 60,000. Over that some are only named:
//! the largest of the user's own and of the user's plugins' until none is
//! left, and then the largest of the project's and of its plugins'; of two as
//! large the first by path.
//!
//! One file under several names counts once, by the first of these: a
//! project's `rules` folder, the shared one, `AGENTS.md` and `GEMINI.md` of a
//! project (the deepest folder's), a project's plugin, a user's plugin. The
//! user's `AGENTS.md` and `GEMINI.md` give way to any of them that loads at
//! the start. Three do not make them: a project's plugin, a project's
//! `AGENTS.md` or `GEMINI.md` that leads out of the repository, and the same
//! path, when the agent starts in the user's folder. There the file is sent
//! twice.
//!
//! Skills: `agy`'s own and `~/.gemini/skills`, the project's by path, the
//! shared ones, `~/.agents/skills`; the first of a name is used, except that
//! a plugin's stands beside it. One that waits to be asked for keeps its
//! name from the others. A rule or skill whose front matter `agy` cannot
//! read is passed by.
//!
//! A plugin is known by the name in its manifest, or else by its folder's;
//! `config.json` and its servers go by the folder. Of one name the first
//! that is on is used, and the project's before the user's, whose servers
//! start all the same. Of a skill that two plugins have, file for file, the
//! first is used, a project's before the user's.
//!
//! Hooks have names, and one that is switched off by name anywhere is off
//! everywhere. One entry that makes no sense takes its whole file with it.
//!
//! A server is started as the first file defines it: the user's, a plugin's,
//! then the project's from the root down. Whether the model is told of it
//! says the user's file when it names it, else the plugin's, else the
//! project's last that does. One with a field `agy` cannot read is dropped alone.
//!
//! In both files a key counts in any letter case, and the last of two.
//!
//! `antigravity-cli/hooks.json` and `antigravity-cli/mcp_config.json` are not
//! read: where `config/.migrated` is not there yet, the next start of `agy`
//! moves them over those in `config` and leaves links.
//!
//! Trust (`trustedWorkspaces`) made no difference to any of it under `-p`.
//!
//! Workflows and other slash commands are messages someone sends, and what
//! ships with `agy` is no one's setting: neither is shown.
//!
//! Seen in runs of 1.6.3 and not told here, since each is rare and copying it
//! costs more than it tells. Matchers go by the `regex` crate with two rules
//! added, where `agy` goes by Go's: it also takes `a{`, `{x}`, `a{,2}` and
//! `\Q..\E`, and refuses `(?x)`, `(?u)` and `\u0072`. In JSON it also takes
//! `\ud800`, `1e999` and more than 128 levels. Of a plugin's server and a
//! project's own that come to one name (`web_db`) it starts the project's;
//! of two plugin folders of one name whose manifests differ in it, what the
//! first says of a server being disabled does not hold for the second.

mod text;

use super::front::{ASKED, LONG, Of, Unread, front};
use super::{Roots, ancestors, instruction, lexical, shadow, shown, source, target, unread};
use ahjo_harness_contract::shape::{
    Basis, Fact, Hook, HookAt, Instruction, Load, Mode, Origin, SeenSkill, Server, Setting, Shape,
    events,
};
use serde_json::{Map, Value};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use text::{commented, json, marked, strict};

/// The version the rules here were checked with, as it gives it itself.
pub const CHECKED: &str = "1.6.3";
const SOURCE: &str = "agy 1.6.3";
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

/// What `agy` knows of a server.
const SERVER: &[&str] = &[
    "command",
    "args",
    "env",
    "cwd",
    "serverUrl",
    "url",
    "headers",
    "authProviderType",
    "oauth",
    "disabled",
    "enabledTools",
    "disabledTools",
    "tools",
    "timeoutSeconds",
];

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
    /// The name of its folder.
    name: String,
    /// The folders of its skills, the one every plugin has last.
    skills: Vec<PathBuf>,
    /// Why it is off.
    off: Option<String>,
    /// One of the project's.
    project: bool,
    /// Off for one of the project's, which leaves its servers running.
    replaced: bool,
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
/// file, a `.git` folder that is a repository, or Jujutsu's `.jj`. `agy` looks
/// in no more than 20.
fn repository(dir: &Path) -> Option<PathBuf> {
    dir.ancestors()
        .take(20)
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
/// nowhere stays as it is written; so does a file that this node cannot
/// read, which `notes` names.
fn inlined(
    text: &str,
    base: &Path,
    bound: Option<&Path>,
    home: &Path,
    notes: &mut Vec<String>,
) -> (String, Vec<PathBuf>) {
    let (mut out, mut files) = (String::new(), vec![]);
    let mut rest = text;
    while let Some(at) = rest.find("@[") {
        // Up to the bracket that ends its label it stands or falls as one.
        let Some(end) = rest[at..].find([']', '\n']).map(|end| at + end) else {
            break;
        };
        // No path is longer than this.
        let address = rest[end..].strip_prefix("](").and_then(|after| {
            let mut near = after.char_indices().take(4096);
            let (to, c) = near.find(|(_, c)| [')', '\n'].contains(c))?;
            (c == ')').then(|| (&after[..to], &after[to + 1..]))
        });
        let file = address.and_then(|(to, after)| {
            let to = match to.strip_prefix("~/") {
                Some(rest) => home.join(rest),
                None => base.join(to),
            };
            let to = to.canonicalize().ok().filter(|to| inside(bound, to))?;
            let text = super::reading::bytes(&to)
                .map_err(|why| {
                    if !to.is_dir() {
                        notes.push(unread(&to, &format!("text, and a rule imports it: {why}")));
                    }
                })
                .ok()?;
            Some((to, String::from_utf8_lossy(&text).into_owned(), after))
        });
        match file {
            Some((file, text, after)) => {
                out.push_str(&rest[..at]);
                out.push_str(body(&text).trim_end());
                files.push(file);
                rest = after;
            }
            None => {
                out.push_str(&rest[..=end]);
                rest = &rest[end + 1..];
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
        let said = switches(&file, &mut self.shape.notes);
        self.shape.files.push(source(&file, Origin::User, false));
        let bases = std::iter::once((&self.shared, false));
        let bases = bases.chain(self.project.iter().map(|base| (base, true)));
        let mut found: Vec<Plugin> = vec![];
        // By folder, what the manifests of the user's say of being off.
        let mut users: BTreeMap<String, (PathBuf, bool)> = BTreeMap::new();
        // By name, the first that is on: of the user's and of the project's.
        let mut holders: BTreeMap<(bool, String), PathBuf> = BTreeMap::new();
        let mut names = vec![];
        for (base, project) in bases {
            let mut folders = entries(&base.path.join("plugins"));
            // As text, so that a copy (`web-old`) goes before `web/`.
            folders.sort_by_cached_key(|path| shown(&path.join("")));
            for path in folders {
                let manifests = MANIFESTS.iter().map(|at| path.join(at));
                let manifests: Vec<PathBuf> = manifests.filter(|at| at.is_file()).collect();
                let Some(first) = manifests.first() else {
                    continue;
                };
                if !base.holds(&path) {
                    continue;
                }
                let name = name_of(&path);
                let origin = Origin::Plugin;
                // The first that agy can read.
                let read = manifests.iter().find_map(|at| {
                    self.shape.files.push(source(at, origin, false));
                    let text = json(at, &mut self.shape.notes, commented);
                    Some((at, text.filter(manifested)?))
                });
                let (manifest, text) = match read {
                    Some((at, text)) => (at, Some(text)),
                    None => (first, None),
                };
                if let Some(text) = text.as_ref().filter(|_| !project) {
                    let said = (manifest.clone(), text["disabled"] == true);
                    users.insert(name.clone(), said);
                }
                let switched = |by: &Path| format!("the plugin is switched off in {}", shown(by));
                let mut off = match (&text, said["plugins"][&name]["enabled"].as_bool()) {
                    (None, _) => Some(format!(
                        "agy passes the plugin by: it cannot read {}",
                        shown(manifest)
                    )),
                    (_, Some(true)) => None,
                    (_, Some(false)) => Some(switched(&file)),
                    (Some(text), None) => match users.get(&name) {
                        Some((by, off)) => off.then(|| switched(by)),
                        None => (text["disabled"] == true).then(|| switched(manifest)),
                    },
                };
                let mut text = text.unwrap_or_default();
                let known = text["name"].as_str().filter(|name| !name.is_empty());
                let known = (project, known.unwrap_or(&name).to_owned());
                if off.is_none() {
                    match holders.get(&known) {
                        Some(by) => off = Some(format!("{} has the same name", shown(by))),
                        None => drop(holders.insert(known.clone(), path.clone())),
                    }
                }
                names.push(known.1);
                let more = text["skills"].take();
                let more = match more {
                    Value::Array(list) => list,
                    one => vec![one],
                };
                let more = more.iter().filter_map(Value::as_str);
                let more = more.filter(|at| !at.is_empty()).chain(["skills"]);
                let mut skills = vec![];
                for folder in more.map(|at| lexical(&path.join(at))) {
                    if !skills.contains(&folder) {
                        skills.push(folder);
                    }
                }
                found.push(Plugin {
                    off,
                    folder: Folder {
                        path,
                        origin,
                        bound: base.bound.clone(),
                    },
                    name,
                    skills,
                    project,
                    replaced: false,
                });
            }
        }
        for (plugin, known) in found.iter_mut().zip(names) {
            let by = holders.get(&(true, known));
            if let Some(by) = by.filter(|_| !plugin.project && plugin.off.is_none()) {
                plugin.off = Some(format!("{} is used in its place", shown(by)));
                plugin.replaced = true;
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
        let Ok(text) = super::reading::bytes(path) else {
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
            let front = match front(&text, Of::AgyRule(&["globs", "glob"])) {
                Ok(front) => front,
                Err(Unread::Refused) => {
                    rule.off("it has no front matter that agy can read");
                    return Some(rule);
                }
                Err(Unread::Long) => {
                    rule.item.basis = Some(Basis::Unknown);
                    rule.off(LONG);
                    return Some(rule);
                }
            };
            let said = |key: &str| front.get(key).filter(|value| !value.is_empty());
            match said("trigger").map(|when| when.trim()) {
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
            let bound = folder.bound.as_deref();
            let notes = &mut self.shape.notes;
            let (text, imports) = inlined(used, base, bound, self.home, notes);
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
        // In the order that decides the name of a file that has several.
        let mut found: Vec<(PathBuf, usize, Kind)> = vec![];
        let from = |of: &Folder| Folder {
            path: of.path.clone(),
            origin: of.origin,
            bound: of.bound.clone(),
        };
        // Each with why none of its rules loads.
        let mut folders = vec![(from(&self.shared), None)];
        folders.extend(self.project.iter().map(|own| (from(own), None)));
        let own = folders.len();
        let plugins = self.plugins.iter();
        folders.extend(plugins.map(|plugin| (from(&plugin.folder), plugin.off.clone())));
        let listed = |at: usize| {
            let files = entries(&folders[at].0.path.join("rules"));
            let files = files.into_iter().filter(|path| {
                let end = path.extension();
                end.is_some_and(|end| end == "md")
            });
            files.map(move |path| {
                let whole = at >= own && ["AGENTS.md", "GEMINI.md"].contains(&&*name_of(&path));
                let kind = if whole { Kind::Always } else { Kind::Listed };
                (path, at, kind)
            })
        };
        found.extend((1..own).chain([0]).flat_map(listed));
        let project = folders.len();
        let is_theirs = |at: &usize| self.plugins[at - own].project;
        let (theirs, users): (Vec<_>, Vec<_>) = (own..project).partition(is_theirs);
        let in_plugins: Vec<_> = theirs
            .iter()
            .chain(&users)
            .copied()
            .flat_map(listed)
            .collect();
        let whole = Folder {
            path: bound.to_owned(),
            origin: Origin::Project,
            bound: Some(bound.to_owned()),
        };
        folders.push((whole, None));
        for level in self.levels.iter().rev() {
            // These count when the folder is a link out of the repository, too.
            let inner = FOLDERS.iter().map(|name| level.join(name));
            for at in std::iter::once(level.clone()).chain(inner) {
                for name in ["GEMINI.md", "AGENTS.md"] {
                    found.push((at.join(name), project, Kind::Always));
                }
            }
        }
        found.extend(in_plugins);

        let user = user.into_iter().map(|path| (path, 0, Kind::Always));
        let mut all = self.once(user, &folders);
        let mut rest = self.once(found.into_iter(), &folders);
        rest.sort_by_cached_key(|(at, rule)| {
            if (own..project).contains(at) {
                // As found: the user's plugins, then the project's.
                return (0, *at, String::new());
            }
            let deep = Path::new(&rule.item.path).components().count();
            (1, deep, rule.item.path.clone())
        });
        // A file of the user's gives way to its other name, where that one is
        // sent, is not a project's plugin's and is in the repository when it
        // is a project's.
        let real = |rule: &Rule| Path::new(&rule.item.path).canonicalize().ok();
        let inside = bound.canonicalize().unwrap_or_else(|_| bound.to_owned());
        let leads_out = |rule: &Rule| real(rule).is_none_or(|at| !at.starts_with(&inside));
        for (_, rule) in &mut all {
            let other = rest.iter().find(|(at, other)| {
                other.item.load == Load::Start
                    && !theirs.contains(at)
                    && real(other) == real(rule)
                    && other.item.path != rule.item.path
                    && !(*at == project && leads_out(other))
            });
            if let Some((_, other)) = other.filter(|_| rule.item.load == Load::Start) {
                rule.off(format!("the same file as {}", other.item.path));
            }
        }
        all.append(&mut rest);
        // The user's and their plugins', which give way before the project's.
        let first = |at: usize| at == 0 || users.contains(&at);
        let mut out = all;

        loop {
            let counted = out.iter().filter(|(_, rule)| rule.item.load == Load::Start);
            let (sum, count) = counted.fold((0, 0), |(sum, n), (_, r)| (sum + r.size, n + 1));
            // With a line break between two.
            if sum + count <= BUDGET + 1 {
                break;
            }
            // Of two as large the first by path goes.
            let counted = out.iter_mut().filter(|(_, r)| r.item.load == Load::Start);
            let largest =
                counted.max_by_key(|(at, r)| (first(*at), r.size, Reverse(r.item.path.clone())));
            let Some((_, largest)) = largest else { break };
            largest.stands(
                Load::Later,
                "over the 60,000 bytes that rules share: the model is only given its path",
            );
        }
        for (_, rule) in out {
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

    /// The rules among `found` that are there, each with its folder. Of several
    /// names for one file the first is used, those in a plugin that is off left
    /// out.
    fn once(
        &mut self,
        found: impl Iterator<Item = (PathBuf, usize, Kind)>,
        folders: &[(Folder, Option<String>)],
    ) -> Vec<(usize, Rule)> {
        let mut seen: BTreeMap<PathBuf, String> = BTreeMap::new();
        let mut out = vec![];
        for (path, at, kind) in found {
            let (folder, off) = &folders[at];
            let Some(mut rule) = self.rule(&path, folder, kind) else {
                continue;
            };
            if let Some(why) = off {
                rule.off(why);
                out.push((at, rule));
                continue;
            }
            let real = path.canonicalize().unwrap_or(path);
            match seen.get(&real) {
                Some(first) => rule.off(format!("the same file as {first}")),
                None => {
                    seen.insert(real, rule.item.path.clone());
                }
            }
            out.push((at, rule));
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
        let notes = &mut self.shape.notes;
        let mut out = skills_in(&self.own.path.join("skills"), &self.own, notes);
        let own = user(gemini.clone());
        out.extend(skills_in(&gemini.join("skills"), &own, notes));
        let mut project = vec![];
        for folder in &self.project {
            project.extend(skills_in(&folder.path.join("skills"), folder, notes));
        }
        project.sort_by(|a: &SeenSkill, b| a.path.cmp(&b.path));
        out.append(&mut project);
        let shared = self.shared.path.join("skills");
        out.extend(skills_in(&shared, &self.shared, notes));
        let agents = self.home.join(".agents");
        let theirs = user(agents.clone());
        out.extend(skills_in(&agents.join("skills"), &theirs, notes));
        let mut out = first_of_each(out);
        // By name and description, those of plugins that load.
        let mut seen: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
        let (theirs, users): (Vec<_>, Vec<_>) = self.plugins.iter().partition(|p| p.project);
        for plugin in theirs.into_iter().chain(users) {
            let mut skills = vec![];
            for folder in &plugin.skills {
                let mut own = skills_of(vec![folder.clone()], &plugin.folder, notes);
                // One that is a skill itself is not looked through, but for
                // the folder that every plugin has.
                if own.is_empty() || *folder == plugin.folder.path.join("skills") {
                    own.extend(skills_in(folder, &plugin.folder, notes));
                }
                skills.append(&mut own);
            }
            let mut skills = first_of_each(skills);
            for skill in &mut skills {
                if plugin.off.is_some() {
                    (skill.load, skill.why) = (Load::Off, plugin.off.clone());
                }
                if skill.load == Load::Off {
                    continue;
                }
                let same = (skill.name.clone(), skill.description.clone());
                let same = seen.entry(same).or_default();
                match same.iter().find(|path| alike(path, &skill.path)) {
                    Some(path) => {
                        skill.load = Load::Off;
                        skill.why = Some(format!("the same, file for file, as {path}"));
                    }
                    None => same.push(skill.path.clone()),
                }
            }
            out.append(&mut skills);
        }
        self.shape.skills = out;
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
            let value = json(&path, &mut self.shape.notes, marked);
            let Some(Value::Object(mut names)) = value else {
                continue;
            };
            names.values_mut().for_each(spelled_hook);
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
        let mut files = vec![(&self.shared, String::new(), None, None)];
        for plugin in &self.plugins {
            let (off, silent) = match plugin.replaced {
                true => (None, plugin.off.clone()),
                false => (plugin.off.clone(), None),
            };
            let plain = |c: char| c.is_ascii_alphanumeric() || "-_".contains(c);
            let name = plugin.name.replace(|c| !plain(c), "_");
            files.push((&plugin.folder, format!("{name}_"), off, silent));
        }
        files.extend(self.project.iter().map(|f| (f, String::new(), None, None)));
        let mut out: Vec<Server> = vec![];
        // Of each name, why the model is not told of it, if so. That says the
        // user's file, else a plugin's, else the project's last.
        let mut told: BTreeMap<String, Option<String>> = BTreeMap::new();
        let mut firm = BTreeSet::new();
        for (folder, prefix, off, silent) in files {
            let path = folder.path.join("mcp_config.json");
            if folder.origin == Origin::User || path.is_file() {
                self.shape.files.push(source(&path, folder.origin, false));
            }
            let mut off = off;
            if path.is_file() && !folder.holds(&path) {
                off = Some("the file leads out of the repository".into());
            }
            let value = json(&path, &mut self.shape.notes, commented);
            let mut value = value.unwrap_or_default();
            // Those of two spellings count together.
            let maps = value.as_object_mut().into_iter().flatten();
            let maps = maps.filter(|(key, _)| key.eq_ignore_ascii_case("mcpServers"));
            for (name, v) in maps.filter_map(|(_, map)| map.as_object_mut()).flatten() {
                spelled(v, SERVER);
                let v = &*v;
                let name = format!("{prefix}{name}");
                let said = |key: &str| v[key].as_str().filter(|text| !text.is_empty());
                let address = said("serverUrl").or_else(|| said("url"));
                let mut why = off.clone();
                if why.is_none() {
                    why = misread(v).map(|key| format!("agy cannot read its `{key}`"));
                }
                if why.is_none() && address.is_none() && said("command").is_none() {
                    why = Some("it has neither a command nor a url".into());
                }
                if why.is_none() {
                    if silent.is_some() {
                        // What it says itself does not count.
                        told.entry(name.clone()).or_insert(silent.clone());
                    } else if !firm.contains(&name) {
                        let off = v["disabled"] == true;
                        let off = off.then(|| format!("disabled in {}", shown(&path)));
                        told.insert(name.clone(), off);
                        if folder.origin != Origin::Project {
                            firm.insert(name.clone());
                        }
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
            if let Some(Some(why)) = told.get(&server.name) {
                server.on = false;
                server.why = Some(format!(
                    "{why}: the model is not told of it, though agy starts it"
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
        let notes = &mut self.shape.notes;
        let own = json(&file, notes, strict).unwrap_or_default();
        let managed = json(&admin, notes, strict).unwrap_or_default();
        // It was read for the plugins, where a note says if it does not read.
        let switches = switches(&shared, &mut vec![]);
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
                Basis::Inferred,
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
            "agy 1.6.3, --app_data_dir",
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
            "agy 1.6.3, -p",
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
            "agy 1.6.3, --help",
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
        for level in &self.levels {
            for path in FOLDERS.iter().map(|name| level.join(name)) {
                if path.is_dir() && !inside(Some(bound), &path) {
                    self.shape.notes.push(format!(
                        "{} leads out of the repository, so only its AGENTS.md and GEMINI.md count",
                        shown(&path)
                    ));
                }
            }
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

/// The skills right in `folder`, by the path of their files.
fn skills_in(folder: &Path, of: &Folder, notes: &mut Vec<String>) -> Vec<SeenSkill> {
    skills_of(entries(folder), of, notes)
}

/// Those of `folders` that are a skill, by path.
fn skills_of(folders: Vec<PathBuf>, of: &Folder, notes: &mut Vec<String>) -> Vec<SeenSkill> {
    let mut one = |entry: PathBuf| {
        let file = entry.join("SKILL.md");
        let text = file.exists().then(|| super::reading::bytes(&file))?;
        let Ok(text) = text else {
            notes.push(unread(&file, "text"));
            return None;
        };
        let front = front(&String::from_utf8_lossy(&text), Of::AgySkill);
        let long = front == Err(Unread::Long);
        let said = |key: &str| {
            front
                .as_ref()
                .ok()?
                .get(key)
                .filter(|v| !v.is_empty())
                .cloned()
        };
        let asked = said(ASKED).unwrap_or_default().to_lowercase();
        let why = if !of.holds(&file) {
            Some("it leads out of the repository")
        } else if long {
            Some(LONG)
        } else if front.is_err() {
            Some("it has no front matter that agy can read, so agy passes it by")
        } else {
            let yes = ["true", "yes", "on", "y"].contains(&&*asked);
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
            basis: Some(if long {
                Basis::Unknown
            } else {
                Basis::Observed
            }),
            modes: vec![],
        })
    };
    let mut out: Vec<SeenSkill> = folders.into_iter().filter_map(&mut one).collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// `skills` with each file once and only the first of a name on. One that
/// is passed by takes no name from another; one that waits to be asked for
/// does. The home folder's are the user's and the project's.
fn first_of_each(skills: Vec<SeenSkill>) -> Vec<SeenSkill> {
    let (mut used, mut passed): (Vec<_>, Vec<_>) = skills
        .into_iter()
        .partition(|skill| skill.load != Load::Off || skill.why.as_deref() == Some(BY_NAME));
    let mut seen = BTreeSet::new();
    used.retain(|skill| seen.insert(skill.path.clone()));
    passed.retain(|skill| seen.insert(skill.path.clone()));
    shadow(&mut used);
    used.append(&mut passed);
    used
}

/// Whether the folders of these two `SKILL.md` have the same in them, file
/// for file.
fn alike(one: &str, other: &str) -> bool {
    fn files(folder: &Path, out: &mut Vec<PathBuf>) {
        for path in entries(folder) {
            match std::fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => files(&path, out),
                _ => out.push(path),
            }
        }
    }
    let [one, other] = [one, other].map(|path| {
        let folder = Path::new(path).parent().unwrap_or(Path::new(path));
        let mut out = vec![];
        files(folder, &mut out);
        (folder.to_owned(), out)
    });
    let size = |path: &Path| std::fs::metadata(path).map(|meta| meta.len()).ok();
    one.1.len() == other.1.len()
        && one.1.iter().zip(&other.1).all(|(a, b)| {
            a.strip_prefix(&one.0).ok() == b.strip_prefix(&other.0).ok()
                && size(a) == size(b)
                // Two that cannot be read are not known to be the same.
                && super::reading::bytes(a).is_ok_and(|a| super::reading::bytes(b).is_ok_and(|b| a == b))
        })
}

/// A `hooks.json`: hooks by name.
struct HookFile {
    path: String,
    origin: Origin,
    names: Map<String, Value>,
    /// Why none of it runs.
    off: Option<String>,
}

/// `value` with the spelling of `known` for its keys, which `agy` takes in
/// any letter case; the last of several is used.
fn spelled(value: &mut Value, known: &[&str]) {
    let Some(map) = value.as_object_mut() else {
        return;
    };
    let all = std::mem::take(map).into_iter().map(|(key, value)| {
        let own = known.iter().find(|own| own.eq_ignore_ascii_case(&key));
        (own.map_or(key, |own| (*own).to_owned()), value)
    });
    *map = all.collect();
}

fn spelled_hook(hook: &mut Value) {
    const ENTRY: &[&str] = &["matcher", "hooks", "type", "command", "prompt", "timeout"];
    spelled(hook, &[events("agy"), &["enabled"]].concat());
    let lists = hook.as_object_mut().into_iter().flat_map(Map::values_mut);
    for entry in lists.filter_map(Value::as_array_mut).flatten() {
        spelled(entry, ENTRY);
        let inner = entry.get_mut("hooks").and_then(Value::as_array_mut);
        inner.into_iter().flatten().for_each(|v| spelled(v, ENTRY));
    }
}

/// Whether `agy` takes a file of these hooks at all: one value of the wrong
/// type is enough that it does not.
fn sound(names: &Map<String, Value>) -> bool {
    let text = |v: &Value| v.is_null() || v.is_string();
    let whole = |v: &Value| v.is_null() || v.is_i64() || v.is_u64();
    let handler = |v: &Value| {
        let kind = kind(v);
        let said = |key: &str| v[key].as_str().is_some_and(|text| !text.is_empty());
        ["type", "command", "prompt"]
            .iter()
            .all(|key| text(&v[*key]))
            && whole(&v["timeout"])
            && ["command", "prompt"].contains(&kind)
            && said(kind)
    };
    let group = |v: &Value| match &v["hooks"] {
        Value::Null => true,
        Value::Array(inner) => inner.iter().all(handler),
        _ => false,
    };
    let group = |v: &Value| v.is_null() || v.is_object() && text(&v["matcher"]) && group(v);
    names.values().all(|hook| {
        (hook.is_null() || hook.is_object())
            && (hook["enabled"].is_null() || hook["enabled"].is_boolean())
            && events("agy").iter().all(|event| match &hook[*event] {
                Value::Null => true,
                Value::Array(entries) if MATCHED.contains(event) => entries.iter().all(group),
                Value::Array(entries) => entries.iter().all(handler),
                _ => false,
            })
    })
}

/// The type of a hook, `command` when it names none.
fn kind(hook: &Value) -> &str {
    let named = hook["type"].as_str().filter(|kind| !kind.is_empty());
    named.unwrap_or("command")
}

/// Whether `agy` can match a tool's name with this. It takes what the
/// `regex` crate takes, but no repeat of a repeat (the head says what else).
fn matches(matcher: &str) -> bool {
    matcher == "*" || !matcher.contains("**") && regex::Regex::new(matcher).is_ok()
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
                let matcher = entry["matcher"].as_str().filter(|_| matched);
                let one = std::slice::from_ref(entry);
                for (index, v) in inner.map_or(one, Vec::as_slice).iter().enumerate() {
                    let kind = kind(v);
                    let run = v["command"].as_str().or_else(|| v["prompt"].as_str());
                    let mut basis = Basis::Observed;
                    let note = if off.is_some() {
                        off.clone()
                    } else if !known.contains(&event.as_str()) {
                        Some("Antigravity has no such event".into())
                    } else if matched && inner.is_none() {
                        Some("it runs only inside a group with a matcher".into())
                    } else if matcher.is_some_and(|matcher| !matches(matcher)) {
                        Some("agy cannot read its matcher, so it never runs".into())
                    } else if kind == "command" && run.unwrap_or_default().trim().is_empty() {
                        Some("no command, so nothing runs".into())
                    } else if kind == "prompt" {
                        basis = Basis::Unknown;
                        Some("agy takes it, and no run showed what it does".into())
                    } else {
                        None
                    };
                    let place = if matched { (group, index) } else { (0, group) };
                    out.push(Hook {
                        event: event.clone(),
                        matcher: matcher.map(Into::into),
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

/// Which plugins the user switched, from `config.json`. One entry that makes
/// no sense and `agy` passes the file by.
fn switches(file: &Path, notes: &mut Vec<String>) -> Value {
    let value = json(file, notes, strict).unwrap_or_default();
    let mut plugins = value["plugins"].as_object().into_iter().flatten();
    let bad = plugins.find(|(_, plugin)| {
        let on = &plugin["enabled"];
        !plugin.is_object() || !on.is_null() && !on.is_boolean()
    });
    let Some((name, _)) = bad else {
        return value;
    };
    notes.push(format!(
        "{} counts for nothing: agy cannot read what it says of the plugin {name}",
        shown(file)
    ));
    Value::Null
}

/// Whether `agy` takes a plugin with this manifest.
fn manifested(text: &Value) -> bool {
    let words = |v: &Value| v.is_null() || v.is_string();
    let mut texts = ["name", "description", "version"].iter();
    (text.is_null() || text.is_object())
        && texts.all(|key| words(&text[*key]))
        && (text["disabled"].is_null() || text["disabled"].is_boolean())
        && match &text["skills"] {
            Value::Array(list) => list.iter().all(words),
            one => words(one),
        }
}

/// The first field of a server that has a value `agy` cannot read, for which
/// it drops the server.
fn misread(v: &Value) -> Option<&'static str> {
    let words = |v: &Value| v.is_null() || v.is_string();
    let table = |v: &Value| v.as_object().is_some_and(|map| map.values().all(words));
    let good = |key: &str| match (&v[key], key) {
        (Value::Null, _) => true,
        (v, "args" | "enabledTools" | "disabledTools") => {
            v.as_array().is_some_and(|list| list.iter().all(words))
        }
        (v, "env" | "headers") => table(v),
        (v, "oauth") => v.as_object().is_some_and(|map| {
            let told = |key: &str| ["clientid", "clientsecret"].contains(&&*key.to_lowercase());
            map.iter().all(|(key, v)| words(v) || !told(key))
        }),
        (v, "tools") => v
            .as_object()
            .is_some_and(|map| map.values().all(|v| v.is_null() || v.is_object())),
        // The one it knows; no text at all is none of its own, too.
        (v, "authProviderType") => v == "google_credentials",
        (v, "disabled") => v.is_boolean(),
        (v, "timeoutSeconds") => v.is_i64() || v.is_u64(),
        (v, _) => v.is_string(),
    };
    SERVER.iter().copied().find(|key| !good(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entry_that_is_no_hook_spoils_its_file() {
        let good = |entry: Value| {
            let names = serde_json::json!({"a": {"SessionStart": [entry]}});
            sound(names.as_object().unwrap())
        };
        assert!(good(serde_json::json!({"type": "", "command": "x"})));
        assert!(good(
            serde_json::json!({"type": "command", "command": "x", "matcher": "*"})
        ));
        for entry in [
            serde_json::json!({"type": "command"}),
            serde_json::json!({"matcher": "*", "hooks": [{"command": "x"}]}),
            serde_json::json!({"type": "http", "command": "x"}),
            serde_json::json!({"command": "x", "timeout": "5"}),
            serde_json::json!({"command": "x", "timeout": 1.5}),
            serde_json::json!({"type": 1, "command": "x"}),
            serde_json::json!({"type": "prompt", "command": "x"}),
        ] {
            assert!(!good(entry.clone()), "{entry}");
        }
        for beside in ["\"text\"", "[]", "1", "{\"enabled\": \"true\"}"] {
            let text = format!("{{\"$schema\": {beside}, \"a\": null}}");
            assert!(!sound(&serde_json::from_str(&text).unwrap()), "{beside}");
        }
    }

    #[test]
    fn keys_count_in_any_case_and_an_import_ends_with_its_line() {
        let mut hook = serde_json::json!({
            "stop": [{"Command": "a", "command": "b"}],
            "PreToolUse": [{"Hooks": [{"COMMAND": "c"}]}, 5, null]
        });
        spelled_hook(&mut hook);
        assert_eq!(hook["Stop"][0]["command"], "b");
        assert_eq!(hook["PreToolUse"][0]["hooks"][0]["command"], "c");
        for (text, good) in [("*", true), ("a|b", true), ("*_x", false), ("(?!x)", false)] {
            assert_eq!(matches(text), good, "{text}");
        }
        let at = Path::new("/nowhere");
        for text in ["@[a\n](b) @[c](d", "@[@[a](b)]", "@[", "a"] {
            assert_eq!(
                inlined(text, at, None, at, &mut vec![]),
                (text.to_owned(), vec![]),
                "{text}"
            );
        }
    }
}
