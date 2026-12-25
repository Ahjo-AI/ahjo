//! What Pi reads, from `@earendil-works/pi-coding-agent` 1.10.0, the
//! version on the host: its `dist` (`config.js`,
//! `core/resource-loader.js`, `core/skills.js`,
//! `core/settings-manager.js`, `core/package-manager.js`,
//! `core/trust-manager.js`, `core/project-trust.js`,
//! `core/model-resolver.js`, `extensions/mcp/config.js`,
//! `core/extensions/types.d.ts`) and its docs (`configuration.md`,
//! `settings.md`, `security.md`, `mcp.md`). No run was signed in, so
//! every state here is inferred from that source unless it says it
//! cannot be known. `auth.json` in the agent folder is credentials and
//! is never opened. The rule a state rests on is named beside the code,
//! not in the answer.
//!
//! Project trust gates everything in `<folder>/.pi/` and the project's
//! `.agents/skills`, not the context files (trust-manager.js,
//! package-manager.js, resource-loader.js). The nearest saved decision
//! at or above the folder in `<agent folder>/trust.json` counts,
//! `false` too, by canonical path. With none saved, the global
//! `defaultProjectTrust` decides: `always` trusts, `never` does not,
//! and `ask` (the default) asks in an interactive run and answers no
//! without a screen, so headless and relay runs load no project files
//! (project-trust.js). `--approve` and `--no-approve` override for one
//! run and cannot be seen from files, and a user extension's
//! `project_trust` handler decides before the saved decision. Context
//! files load regardless of trust.
//!
//! Instructions: `SYSTEM.md` replaces the system prompt and
//! `APPEND_SYSTEM.md` is added to it, each from `<folder>/.pi/` when
//! trusted, else the agent folder (`$PI_CODING_AGENT_DIR`, else
//! `~/.pi/agent`). Then the context files: the agent folder's first,
//! then every ancestor from the filesystem root down to the folder — no
//! stop at a repository — one per folder, the first of
//! `AGENTS.override.md`, `AGENTS.md`, `AGENTS.MD`, `CLAUDE.md`,
//! `CLAUDE.MD` that is there. The same file by real path loads once,
//! and still wins its folder. A worktree inside its own repository
//! leaves out the main checkout's context file only when the two
//! folders' files have the same name; a submodule is no worktree and
//! the outer repository's file loads too (resource-loader.js
//! `findShadowedContextFile`).
//!
//! Packages: a package that is one file loads as an extension
//! whatever its entry's filter says. A folder's `package.json` `pi`
//! key, when it lists resources, names all it gives, by path, glob
//! and `!`/`+`/`-`
//! patterns; without one its `extensions`, `skills` and `prompts`
//! folders give, and a local folder with none of those loads its
//! `index.ts` as an extension. A package entry with filters, or with
//! `autoload: false` and `+path` entries as `pi config` writes, loads
//! only what it names; the same package in both settings files counts
//! once by name without its version, the project's, unless the
//! project's entry only selects from the user's package
//! (package-manager.js).
//!
//! Settings: the agent folder's `settings.json`, then
//! `<folder>/.pi/settings.json` over it when trusted, objects merged
//! all the way down. `skills`, `extensions`, `prompts` and `packages`
//! are read from each file on its own, so both lists apply. Resources
//! resolve in this order: project settings entries, project folders,
//! user settings entries, user folders, then packages last, and the
//! first entry for a file wins, on or off (package-manager.js). A
//! skill with no description, or whose front matter is no YAML, does not
//! load ([`front`]); one with
//! `disable-model-invocation` is left out of the prompt and
//! runs only when asked for by name.
//!
//! MCP servers are in `<agent folder>/mcp.json` and, when trusted,
//! `.pi/mcp.json`. A project entry with a command, url or type replaces
//! the user's of the same name; one with only `enabled`, `exposure` or
//! `toolExposure` changes the user's entry and keeps the rest.
//! `-builtin:mcp` in `extensions` switches all of MCP off, as does
//! `--no-mcp` for one run (extensions/mcp/config.js,
//! package-manager.js). An entry Pi refuses leaves the user's of its
//! name as it was; of `oauth` only that it is a table is checked here.
//!
//! Not told here, each seen in a run of Pi 1.10.0 and rare. Of several
//! entries for one path Pi keeps the first of packages, project
//! settings, user settings and folders, and ranks it only then, so one
//! switched off in the project's settings and named by a package too
//! loads. The same package twice in one file (Pi: the last), and
//! `autoload: false` with a package that both the user and the project
//! have, or with patterns that contradict each other (Pi: the last). A
//! pattern written as `file://`, `!../../x/../c1`, with spaces round it,
//! or as a glob that leaves the package. A pipe or a device as
//! `.pi/SYSTEM.md` or `AGENTS.md` keeps the next file out, since Pi only
//! asks whether it is there; what Pi then does was not run.
//!
//! Extensions are Pi's hooks: code that registers handlers for events
//! (`session_start`, `tool_call`, …), tools, commands and MCP servers
//! of its own. Which events one handles is read from its text here,
//! never by running it, so a handler registered conditionally or from
//! another file is missed. An extension can also add resources of its
//! own at `resources_discover`, which no file here can show.
//!
//! Checking this reader against Pi itself needs no sign-in: make a
//! scratch agent folder and project, plant a `trust.json` decision or
//! leave none, and from Node import `DefaultResourceLoader` from the
//! installed `@earendil-works/pi-coding-agent`, construct it with the
//! scratch `cwd` and `agentDir`, `await loader.reload()`, and compare
//! `getAgentsFiles()`, `getSkills()`, `getExtensions()` and the system
//! prompt source with this reader's answer for the same folders. Its
//! limits: the loader shows what would load, not what a model got; it
//! does not ask the trust question an interactive run asks; and MCP
//! servers and the model a session picks are not in its answer.

use super::{
    Recorder, Roots, ancestors, canonical, front, front_matter, git_root, ignored_by, instruction,
    leaves, lexical, main_root, path_glob, shown, target,
};
use ahjo_harness_contract::shape::{
    Basis, Fact, Hook, HookAt, Instruction, Load, Mode, Origin, SeenSkill, Server, Setting, Shape,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The version the rules here were checked with, as it gives it itself.
pub const CHECKED: &str = "1.10.0";

fn agent_dir(roots: &Roots) -> PathBuf {
    match roots.env.get("PI_CODING_AGENT_DIR") {
        Some(dir) if !dir.is_empty() => expand(roots, dir),
        _ => roots.home.dir.join(".pi/agent"),
    }
}

fn expand(roots: &Roots, written: &str) -> PathBuf {
    match written.strip_prefix("~/") {
        Some(rest) => roots.home.dir.join(rest),
        None if written == "~" => roots.home.dir.clone(),
        None => PathBuf::from(written),
    }
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array()
        .map(|a| {
            a.iter()
                .filter_map(|x| x.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

/// How project trust stands for this folder.
#[derive(Clone, Copy, PartialEq)]
enum TrustState {
    Trusted,
    NotTrusted,
    /// No saved decision and `defaultProjectTrust` asks: interactive
    /// asks, headless and relay load no project files.
    Ask,
    /// Nothing in the folder needs trust.
    NotNeeded,
}

struct Trust {
    state: TrustState,
    /// The file the decision rests on, named in every reason.
    from: String,
    why: String,
    /// A user extension handles `project_trust` and can decide first.
    handler: Option<String>,
}

impl Trust {
    fn trusted(&self) -> bool {
        matches!(self.state, TrustState::Trusted | TrustState::NotNeeded)
    }

    /// Why a project thing does not load, naming the deciding file.
    fn waits(&self) -> String {
        match self.state {
            TrustState::Ask => format!(
                "no saved trust decision in {}; an interactive run asks, and headless and relay runs do not load it",
                self.from
            ),
            _ => format!("the project is not trusted, by {}", self.from),
        }
    }

    fn basis(&self) -> Basis {
        if self.state == TrustState::Ask || self.handler.is_some() {
            Basis::Unknown
        } else {
            Basis::Inferred
        }
    }

    fn modes(&self) -> Vec<Mode> {
        if self.state == TrustState::Ask {
            vec![Mode::Headless, Mode::Relay]
        } else {
            vec![]
        }
    }
}

/// Whether anything in the folder needs a trust decision
/// (project-trust.js): the project's `.pi` files and folders, and
/// `.agents/skills` in the folder or an ancestor, home's own aside.
fn needs_trust(roots: &Roots, dir: &Path) -> bool {
    let pi = dir.join(".pi");
    if ["settings.json", "mcp.json", "SYSTEM.md", "APPEND_SYSTEM.md"]
        .iter()
        .any(|n| pi.join(n).is_file())
        || ["extensions", "skills", "prompts", "themes"]
            .iter()
            .any(|n| pi.join(n).is_dir())
    {
        return true;
    }
    let home_agents = canonical(&roots.home.dir.join(".agents/skills"));
    ancestors(dir).iter().any(|d| {
        d.join(".agents/skills").is_dir() && canonical(&d.join(".agents/skills")) != home_agents
    })
}

fn trust(
    rec: &mut Recorder,
    roots: &Roots,
    agent: &Path,
    dir: &Path,
    global_file: &Path,
    global: &Value,
) -> Trust {
    let store = agent.join("trust.json");
    rec.record(&store, Origin::User, false, true);
    let saved = rec.json(&store, Origin::User, false);
    let decision = |v: &Value| v.is_null() || v.is_boolean();
    let whole = |v: &Value| v.as_object().is_some_and(|map| map.values().all(decision));
    if store.is_file() && !saved.as_ref().is_some_and(whole) {
        rec.notes.push(format!(
            "Pi stops with an error here: {} is not a table of folders with true, false or null",
            shown(&store)
        ));
    }
    // A user extension's `project_trust` handler decides before the
    // saved decision (project-trust.js). Reading its text is all a
    // reader may do.
    let mut handler = None;
    let mut user_extensions = extension_files(rec, &agent.join("extensions"), Origin::User);
    for written in entries_of(global, "extensions") {
        if written.starts_with(['!', '+', '-']) || written.contains(['*', '?']) {
            continue;
        }
        let path = expand(roots, &written);
        let path = if path.is_absolute() {
            path
        } else {
            agent.join(&path)
        };
        if path.is_dir() {
            user_extensions.extend(extension_files(rec, &path, Origin::User));
        } else if path.is_file() {
            user_extensions.push(path);
        }
    }
    for file in user_extensions {
        if super::reading::text(&file).is_ok_and(|t| t.contains("project_trust")) {
            handler = Some(shown(&file));
            break;
        }
    }
    if !needs_trust(roots, dir) {
        return Trust {
            state: TrustState::NotNeeded,
            from: shown(&store),
            why: "nothing in this folder needs a trust decision; context files load regardless"
                .into(),
            handler,
        };
    }
    // The nearest saved decision at or above the folder, by canonical
    // path, `false` too (trust-manager.js).
    let here = canonical(dir);
    let mut nearest: Option<(usize, bool)> = None;
    if let Some(map) = saved.as_ref().and_then(Value::as_object) {
        for (path, decision) in map {
            let Some(decision) = decision.as_bool() else {
                continue;
            };
            let at = canonical(Path::new(path));
            if here.starts_with(&at) {
                let depth = at.components().count();
                if nearest.is_none_or(|(d, _)| depth >= d) {
                    nearest = Some((depth, decision));
                }
            }
        }
    }
    if let Some((_, decision)) = nearest {
        return Trust {
            state: if decision {
                TrustState::Trusted
            } else {
                TrustState::NotTrusted
            },
            from: shown(&store),
            why: format!(
                "the nearest saved decision in {} is {}",
                shown(&store),
                if decision { "trust" } else { "do not trust" }
            ),
            handler,
        };
    }
    match global["defaultProjectTrust"].as_str() {
        Some("always") => Trust {
            state: TrustState::Trusted,
            from: shown(global_file),
            why: format!(
                "defaultProjectTrust is \"always\" in {}",
                shown(global_file)
            ),
            handler,
        },
        Some("never") => Trust {
            state: TrustState::NotTrusted,
            from: shown(global_file),
            why: format!("defaultProjectTrust is \"never\" in {}", shown(global_file)),
            handler,
        },
        _ => Trust {
            state: TrustState::Ask,
            from: shown(&store),
            why: format!(
                "no saved decision in {} and defaultProjectTrust asks: an interactive run asks, headless and relay runs do not load project files; --approve or --no-approve decides for one run",
                shown(&store)
            ),
            handler,
        },
    }
}

pub fn read(roots: &Roots, dir: &Path) -> Shape {
    let mut shape = Shape::default();
    let mut rec = Recorder::default();
    let agent = agent_dir(roots);
    let root = git_root(dir);
    shape.root = root.as_ref().map(|r| shown(r));
    let global_file = agent.join("settings.json");
    let project_file = dir.join(".pi/settings.json");
    rec.record(&global_file, Origin::User, false, true);
    rec.record(&project_file, Origin::Project, false, true);
    let global = rec
        .json(&global_file, Origin::User, false)
        .unwrap_or(Value::Null);
    let project = rec
        .json(&project_file, Origin::Project, false)
        .unwrap_or(Value::Null);
    let trust = trust(&mut rec, roots, &agent, dir, &global_file, &global);
    if let Some(handler) = &trust.handler {
        rec.notes.push(format!(
            "An extension in {handler} handles project_trust and can decide trust before the saved decision; what it decides cannot be told from its text"
        ));
    }

    shape.instructions = instructions(&agent, dir, root.as_deref(), &trust);
    let resources = resources(
        &mut rec,
        roots,
        &agent,
        dir,
        root.as_deref(),
        &global_file,
        &global,
        &project_file,
        &project,
        &trust,
    );
    shape.skills = skills(&resources.skills);
    shape.hooks = hooks(&resources.extensions);
    shape.settings = settings(&global_file, &global, &project_file, &project, &trust);
    shape.servers = servers(
        &mut rec,
        &agent,
        dir,
        &global_file,
        &global,
        &project_file,
        &project,
        &trust,
    );
    shape.facts = facts(
        &mut rec,
        roots,
        &agent,
        &global_file,
        &global,
        &project_file,
        &project,
        &trust,
    );
    if !resources.prompts.is_empty() {
        let on = resources.prompts.iter().filter(|p| p.on).count();
        rec.notes.push(format!(
            "{on} of {} prompt template(s) load as slash commands; they are not instructions or skills",
            resources.prompts.len()
        ));
    }
    for themes in [dir.join(".pi/themes"), agent.join("themes")] {
        if themes.is_dir() {
            rec.notes.push(format!(
                "Themes in {} change how Pi looks and are not shown",
                shown(&themes)
            ));
        }
    }
    rec.notes.push(
        "An extension can add skills, prompts, themes and MCP servers of its own when a session starts; those are in no file here, and a handler registered conditionally or from another file is missed"
            .into(),
    );
    let mut notes: Vec<String> = vec![];
    for note in rec.notes {
        if !notes.contains(&note) {
            notes.push(note);
        }
    }
    shape.notes = notes;
    shape.files = rec.files;
    shape
}

fn instructions(agent: &Path, dir: &Path, root: Option<&Path>, trust: &Trust) -> Vec<Instruction> {
    let mut out: Vec<Instruction> = vec![];
    // The system prompt files: the project's wins over the agent
    // folder's when trusted, for each of the two (resource-loader.js).
    for (name, what) in [
        ("SYSTEM.md", "replaces the system prompt"),
        ("APPEND_SYSTEM.md", "is added to the system prompt"),
    ] {
        let own = dir.join(".pi").join(name);
        let project = instruction(&own, Origin::Project, Load::Start);
        let global = instruction(&agent.join(name), Origin::User, Load::Start);
        match (project, global) {
            (Some(mut p), global) if trust.trusted() => {
                p.basis = Some(Basis::Inferred);
                p.why = Some(what.into());
                out.push(p);
                if let Some(mut g) = global {
                    g.load = Load::Off;
                    g.basis = Some(Basis::Inferred);
                    g.why = Some(format!("the project's {} is read instead", shown(&own)));
                    out.push(g);
                }
            }
            (Some(mut p), global) => {
                p.load = Load::Off;
                p.basis = Some(trust.basis());
                p.modes = trust.modes();
                p.why = Some(trust.waits());
                out.push(p);
                if let Some(mut g) = global {
                    g.basis = Some(Basis::Inferred);
                    g.why = Some(what.into());
                    out.push(g);
                }
            }
            (None, Some(mut g)) => {
                g.basis = Some(Basis::Inferred);
                g.why = Some(what.into());
                out.push(g);
            }
            (None, None) => {}
        }
    }
    // Context files: the agent folder's, then root down to the folder,
    // one per folder, whatever the trust (resource-loader.js
    // `loadProjectContextFiles`).
    let candidates = [
        "AGENTS.override.md",
        "AGENTS.md",
        "AGENTS.MD",
        "CLAUDE.md",
        "CLAUDE.MD",
    ];
    // A worktree inside its own repository leaves out the main
    // checkout's context file when the two have the same name
    // (`findShadowedContextFile`): the one file is compared, not the
    // folder, and only a real worktree counts, whose `gitdir:` goes
    // through `.git/worktrees/` — a submodule's goes through
    // `.git/modules/` and shadows nothing.
    let shadowed = root.and_then(|r| {
        let git = r.join(".git");
        let text = super::reading::text(&git).ok()?;
        let gitdir = text.trim().strip_prefix("gitdir:")?.trim();
        let gitdir = r.join(gitdir);
        let worktree = gitdir
            .components()
            .collect::<Vec<_>>()
            .windows(2)
            .any(|pair| pair[0].as_os_str() == ".git" && pair[1].as_os_str() == "worktrees");
        if !worktree {
            return None;
        }
        let main = canonical(&main_root(r));
        if main == canonical(r) || !canonical(dir).starts_with(&main) {
            return None;
        }
        let own = candidates.iter().find(|name| r.join(name).is_file())?;
        let theirs = candidates.iter().find(|name| main.join(name).is_file())?;
        (own == theirs).then(|| (main, own.to_string(), r.join(own)))
    });
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut folder = |d: &Path, origin: Origin, out: &mut Vec<Instruction>| {
        let mut winner: Option<String> = None;
        for name in candidates {
            let path = d.join(name);
            let Some(mut i) = instruction(&path, origin, Load::Start) else {
                continue;
            };
            // The folder's first file wins it, even when that file
            // already loaded under another name: a linked `AGENTS.md`
            // still keeps the `CLAUDE.md` beside its target out.
            let first = winner.is_none();
            if first {
                winner = Some(name.to_owned());
            }
            // The same file by real path loads once. A file that does
            // not load here is not recorded as seen: a worktree's
            // `AGENTS.md` linked to the main checkout's still loads,
            // though the main one is shown off.
            let real = shown(&canonical(&path));
            if seen.contains(&real) {
                continue;
            }
            i.basis = Some(Basis::Inferred);
            if let Some((main, shadowed_name, own)) = &shadowed
                && canonical(d) == *main
                && name == shadowed_name
            {
                i.load = Load::Off;
                i.why = Some(format!("the worktree's {} is read instead", shown(own)));
            } else if !first {
                i.load = Load::Off;
                i.why = Some(format!(
                    "{} is read instead",
                    shown(&d.join(winner.as_deref().unwrap_or_default()))
                ));
            }
            if i.load == Load::Start {
                seen.insert(real);
            }
            out.push(i);
        }
    };
    folder(agent, Origin::User, &mut out);
    for d in ancestors(dir) {
        let origin = match root {
            Some(r) if d.starts_with(r) => Origin::Project,
            _ => Origin::Ancestor,
        };
        folder(&d, origin, &mut out);
    }
    out
}

/// One resource file Pi would load, where it came from, and why not when
/// it does not.
struct Resource {
    path: PathBuf,
    origin: Origin,
    on: bool,
    /// Why it is off, naming the file that decided it.
    off_why: Option<String>,
    basis: Basis,
    modes: Vec<Mode>,
    /// Whether Pi enters it at all, so it holds its place against a
    /// later entry for the same file. What waits for trust, and what
    /// an `autoload: false` entry does not name, is never entered: it
    /// is shown only when nothing entered gives the file.
    entered: bool,
}

impl Resource {
    fn new(path: PathBuf, origin: Origin) -> Self {
        Self {
            path,
            origin,
            on: true,
            off_why: None,
            basis: Basis::Inferred,
            modes: vec![],
            entered: true,
        }
    }

    fn off(mut self, why: String) -> Self {
        self.on = false;
        self.off_why = Some(why);
        self
    }
}

#[derive(Default)]
struct Resources {
    skills: Vec<Resource>,
    extensions: Vec<Resource>,
    prompts: Vec<Resource>,
}

/// A path's parts with `.` and `..` cleaned out lexically, as Node's
/// `path.resolve` cleans both sides before `path.relative`
/// (package-manager.js). Links are not followed. The flag says
/// whether the path is absolute.
fn clean_parts(path: &Path) -> (bool, Vec<String>) {
    let mut absolute = false;
    let mut parts: Vec<String> = vec![];
    for part in path.components() {
        match part {
            std::path::Component::RootDir => absolute = true,
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if parts.last().is_some_and(|last| last != "..") {
                    parts.pop();
                } else if !absolute {
                    parts.push("..".into());
                }
            }
            other => parts.push(other.as_os_str().to_string_lossy().into_owned()),
        }
    }
    (absolute, parts)
}

/// `path` cleaned, as a string.
fn cleaned(path: &Path) -> String {
    let (absolute, parts) = clean_parts(path);
    let joined = parts.join("/");
    if absolute {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".into()
    } else {
        joined
    }
}

/// `path` from `base`, with `..` where it leaves `base`, as Node's
/// `path.relative` gives it: a skill under `~/.claude/skills` is
/// `../../.claude/skills/...` from the agent folder, which is the
/// line `pi config` writes to switch it off. Nothing when one side
/// is absolute and the other is not, or the two are the same folder.
fn relative(base: &Path, path: &Path) -> Option<String> {
    let (base_absolute, base_parts) = clean_parts(base);
    let (path_absolute, path_parts) = clean_parts(path);
    if base_absolute != path_absolute {
        return None;
    }
    let common = base_parts
        .iter()
        .zip(&path_parts)
        .take_while(|(a, b)| a == b)
        .count();
    let mut out: Vec<&str> = vec![".."; base_parts.len() - common];
    out.extend(path_parts[common..].iter().map(String::as_str));
    (!out.is_empty()).then(|| out.join("/"))
}

/// An absolute glob pattern with only `//` and a plain segment
/// followed by `..` collapsed: a `.` segment and a trailing slash
/// stay as written, so `/x/./skills/**` and `/x/skills/b/` match
/// nothing, while `/x//skills/**` and `/x/y/../skills/**` match.
fn collapsed(pattern: &str) -> String {
    let mut parts: Vec<&str> = vec![];
    for part in pattern.split('/') {
        match part {
            "" => {}
            ".." if parts.last().is_some_and(|last| {
                *last != ".." && !last.contains(['*', '?', '[', '{', '\\'])
            }) =>
            {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    let mut out = format!("/{}", parts.join("/"));
    if pattern.ends_with('/') && out != "/" {
        out.push('/');
    }
    out
}

/// A pattern as Pi reads it (package-manager.js): a leading `~`
/// expands to the home folder, for `-`, `+` and `!` alike, and the
/// result is cleaned of `.` and `..`, a trailing slash kept, so
/// `-~/.claude/skills/b/` matches nothing. An absolute exact pattern
/// (`+path`, `-path`) is compared as written; an absolute glob
/// (`!pattern` and a plain pattern) collapses only `//` and `x/..`
/// (see [`collapsed`]). A relative pattern is left as written, so
/// `!./skills/bad` still excludes nothing.
fn pattern_forms(pattern: &str, home: &Path, exact: bool) -> Vec<String> {
    if let Some(rest) = pattern.strip_prefix("~/") {
        let expanded = format!("{}/{rest}", shown(home).trim_end_matches('/'));
        let mut clean = cleaned(Path::new(&expanded));
        if pattern.ends_with('/') && !clean.ends_with('/') {
            clean.push('/');
        }
        return vec![clean];
    }
    if pattern == "~" {
        return vec![cleaned(home)];
    }
    if pattern.starts_with('/') && !exact {
        return vec![collapsed(pattern)];
    }
    vec![pattern.to_owned()]
}

/// The names a settings pattern can match a resource by: its path,
/// its path from `base` with `..` where it leaves `base`, its file
/// name, and for a skill its folder's name, path and path from
/// `base` (package-manager.js `matchesAnyPattern`).
fn candidates(path: &Path, base: &Path) -> Vec<String> {
    let mut out = vec![shown(path), cleaned(path)];
    if let Some(rel) = relative(base, path) {
        out.push(rel);
    }
    if let Some(name) = path.file_name() {
        out.push(name.to_string_lossy().into_owned());
    }
    if path.file_name().is_some_and(|n| n == "SKILL.md")
        && let Some(folder) = path.parent()
    {
        out.push(shown(folder));
        out.push(cleaned(folder));
        if let Some(rel) = relative(base, folder) {
            out.push(rel);
        }
        if let Some(name) = folder.file_name() {
            out.push(name.to_string_lossy().into_owned());
        }
    }
    out
}

/// A pattern with `{a,b}` in it, as the patterns it stands for
/// (minimatch, which Pi's patterns use).
fn expand_braces(pattern: &str) -> Vec<String> {
    let Some(open) = pattern.find('{') else {
        return vec![pattern.to_owned()];
    };
    let mut depth = 0;
    let mut close = None;
    for (i, c) in pattern[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(open + i);
                    break;
                }
            }
            _ => {}
        }
    }
    let Some(close) = close else {
        return vec![pattern.to_owned()];
    };
    let inside = &pattern[open + 1..close];
    let mut parts: Vec<String> = vec![];
    let mut depth = 0;
    let mut start = 0;
    for (i, c) in inside.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(inside[start..i].to_owned());
                start = i + 1;
            }
            _ => {}
        }
    }
    if parts.is_empty() {
        return vec![pattern.to_owned()];
    }
    parts.push(inside[start..].to_owned());
    let mut out = vec![];
    for part in parts {
        let joined = format!("{}{part}{}", &pattern[..open], &pattern[close + 1..]);
        out.extend(expand_braces(&joined));
        if out.len() > 64 {
            break;
        }
    }
    out
}

/// A settings glob as minimatch reads it for Pi: `*` and `**` skip a
/// name that starts with a dot, so `!**/b/**` excludes nothing under
/// `~/.claude/skills`; a segment written with its dot still matches.
/// `path_glob` alone also serves ignore files, where `*` does match
/// such names, so the dot rule lives here, for Pi alone.
fn pi_glob(pattern: &str, name: &str) -> bool {
    fn aligned(pattern: &[&str], name: &[&str]) -> bool {
        match pattern {
            [] => name.is_empty(),
            ["**", rest @ ..] => (0..=name.len())
                .take_while(|&i| name[..i].iter().all(|seg| !seg.starts_with('.')))
                .any(|i| aligned(rest, &name[i..])),
            [seg, rest @ ..] => {
                !name.is_empty()
                    && !(seg.contains('*') && !seg.starts_with('.') && name[0].starts_with('.'))
                    && path_glob(seg, name[0])
                    && aligned(rest, &name[1..])
            }
        }
    }
    path_glob(pattern, name)
        && aligned(
            &pattern.split('/').collect::<Vec<_>>(),
            &name.split('/').collect::<Vec<_>>(),
        )
}

fn matches_any_pattern(patterns: &[&str], path: &Path, base: &Path, home: &Path) -> bool {
    let names = candidates(path, base);
    patterns.iter().any(|p| {
        pattern_forms(p, home, false)
            .iter()
            .flat_map(|p| expand_braces(p))
            .any(|p| names.iter().any(|n| pi_glob(&p, n)))
    })
}

/// The names an exact `+path`/`-path` can match: the path and its path
/// from `base`, `..` included, and for a skill its folder's, never a
/// bare file or folder name (package-manager.js
/// `matchesAnyExactPattern`). A leading `./` in the pattern is
/// dropped and a leading `~` expands.
fn matches_any_exact(patterns: &[&str], path: &Path, base: &Path, home: &Path) -> bool {
    let mut names = vec![shown(path), cleaned(path)];
    if let Some(rel) = relative(base, path) {
        names.push(rel);
    }
    if path.file_name().is_some_and(|n| n == "SKILL.md")
        && let Some(folder) = path.parent()
    {
        names.push(shown(folder));
        names.push(cleaned(folder));
        if let Some(rel) = relative(base, folder) {
            names.push(rel);
        }
    }
    patterns.iter().any(|p| {
        let p = p.strip_prefix("./").unwrap_or(p);
        pattern_forms(p, home, true)
            .iter()
            .any(|p| names.iter().any(|n| n == p))
    })
}

/// Whether a settings list leaves `path` on: `!pattern` excludes by
/// glob, `+path` forces in and `-path` forces out, those two exact
/// paths only, in that order (package-manager.js `isEnabledByOverrides`,
/// `splitPatterns`).
fn enabled_by(entries: &[String], path: &Path, base: &Path, home: &Path) -> bool {
    let mut on = true;
    let excluded: Vec<&str> = entries.iter().filter_map(|e| e.strip_prefix('!')).collect();
    if matches_any_pattern(&excluded, path, base, home) {
        on = false;
    }
    let forced_in: Vec<&str> = entries.iter().filter_map(|e| e.strip_prefix('+')).collect();
    if matches_any_exact(&forced_in, path, base, home) {
        on = true;
    }
    let forced_out: Vec<&str> = entries.iter().filter_map(|e| e.strip_prefix('-')).collect();
    if matches_any_exact(&forced_out, path, base, home) {
        on = false;
    }
    on
}

/// The entries of a settings list split as Pi splits them: plain paths,
/// and glob filters over what the plain paths find. An entry with `*`
/// or `?` and no prefix is a filter, not a path (package-manager.js
/// `splitPatterns`).
fn split_entries(entries: &[String]) -> (Vec<&String>, Vec<&str>) {
    let mut plain = vec![];
    let mut filters = vec![];
    for entry in entries {
        if entry.starts_with(['!', '+', '-']) {
            continue;
        }
        if entry.contains(['*', '?']) {
            filters.push(entry.as_str());
        } else {
            plain.push(entry);
        }
    }
    (plain, filters)
}

/// A settings list as written, with the old object form converted on
/// reading: `skills: {customDirectories: [...]}` and its kin
/// (settings-manager.js).
fn entries_of(settings: &Value, kind: &str) -> Vec<String> {
    let value = &settings[kind];
    if value.is_array() {
        return strings(value);
    }
    for key in ["customDirectories", "directories", "paths"] {
        if value[key].is_array() {
            return strings(&value[key]);
        }
    }
    vec![]
}

/// The ignore files in a folder, for the walk under it: `.gitignore`,
/// `.ignore` and `.fdignore` leave files out (package-manager.js).
fn ignore_files(folder: &Path) -> Vec<(PathBuf, PathBuf)> {
    [".gitignore", ".ignore", ".fdignore"]
        .iter()
        .map(|n| (folder.to_owned(), folder.join(n)))
        .collect()
}

/// How skill files are found in one kind of folder.
#[derive(Clone, Copy, PartialEq)]
enum SkillFolder {
    /// `SKILL.md` folders nested, and `*.md` directly in the top folder.
    Plain,
    /// `.agents/skills`: a `*.md` in a subfolder is a skill too.
    Agents,
}

/// Skill files under a folder: a folder holding `SKILL.md` is a skill
/// and is not searched further (skills.js, package-manager.js).
fn skill_files(folder: &Path, kind: SkillFolder) -> Vec<PathBuf> {
    fn go(
        folder: &Path,
        kind: SkillFolder,
        depth: usize,
        ignores: &[(PathBuf, PathBuf)],
        out: &mut Vec<PathBuf>,
    ) {
        if folder.join("SKILL.md").is_file() && depth > 0 {
            out.push(folder.join("SKILL.md"));
            return;
        }
        if depth == 0 && folder.join("SKILL.md").is_file() {
            out.push(folder.join("SKILL.md"));
            return;
        }
        let mut ignores = ignores.to_vec();
        ignores.extend(ignore_files(folder));
        let Ok(entries) = std::fs::read_dir(folder) else {
            return;
        };
        let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            if ignored_by(&ignores, &path, path.is_dir()).is_some() {
                continue;
            }
            if path.is_dir() && depth < 8 {
                go(&path, kind, depth + 1, &ignores, out);
            } else if path.is_file()
                && name.ends_with(".md")
                && (match kind {
                    SkillFolder::Plain => depth == 0,
                    // A loose file directly in `.agents/skills` is no
                    // skill; one in a subfolder is (skills.js).
                    SkillFolder::Agents => depth > 0,
                })
            {
                out.push(path);
            }
        }
    }
    let mut out = vec![];
    go(folder, kind, 0, &[], &mut out);
    out
}

/// Extension entries in a folder: its `package.json` `pi.extensions`,
/// else its `index.ts`/`index.js`, else each `.ts`/`.js` file and each
/// subfolder's entries (package-manager.js).
fn extension_files(rec: &mut Recorder, folder: &Path, origin: Origin) -> Vec<PathBuf> {
    if let Some(entries) = manifest_entries(rec, folder, "extensions", origin) {
        return entries;
    }
    for name in ["index.ts", "index.js"] {
        if folder.join(name).is_file() {
            return vec![folder.join(name)];
        }
    }
    let ignores = ignore_files(folder);
    let mut out = vec![];
    let Ok(entries) = std::fs::read_dir(folder) else {
        return out;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        if ignored_by(&ignores, &path, path.is_dir()).is_some() {
            continue;
        }
        if path.is_file() && (name.ends_with(".ts") || name.ends_with(".js")) {
            out.push(path);
        } else if path.is_dir() {
            if let Some(found) = manifest_entries(rec, &path, "extensions", origin) {
                out.extend(found);
            } else {
                for index in ["index.ts", "index.js"] {
                    if path.join(index).is_file() {
                        out.push(path.join(index));
                    }
                }
            }
        }
    }
    out
}

/// A folder's `package.json` `pi` key, when it is a manifest: it
/// holds a list of strings for `extensions`, `skills`, `prompts` or
/// `themes`. A key that only describes the package, with an `image`,
/// a `video` or a `changelogPath`, is no manifest and the convention
/// folders give (package-manager.js `readPiManifest`,
/// `hasManifestResourceFields`; pi-manifest.js).
fn pi_manifest(rec: &mut Recorder, folder: &Path, origin: Origin) -> Option<Value> {
    let pkg = rec.json(&folder.join("package.json"), origin, false)?;
    let manifest = pkg.get("pi")?;
    let lists_resources = ["extensions", "skills", "prompts", "themes"]
        .iter()
        .any(|kind| {
            manifest[kind]
                .as_array()
                .is_some_and(|entries| entries.iter().all(Value::is_string))
        });
    lists_resources.then(|| manifest.clone())
}

/// What a folder's `package.json` `pi.<kind>` names, when it names any
/// that are there: how an extension folder's entries are resolved
/// (package-manager.js `resolveExtensionEntries`).
fn manifest_entries(
    rec: &mut Recorder,
    folder: &Path,
    kind: &str,
    origin: Origin,
) -> Option<Vec<PathBuf>> {
    let manifest = pi_manifest(rec, folder, origin)?;
    let named = strings(&manifest[kind]);
    let found: Vec<PathBuf> = named
        .iter()
        .map(|p| lexical(&folder.join(p)))
        .filter(|p| p.exists())
        .collect();
    (!found.is_empty()).then_some(found)
}

fn md_files(folder: &Path) -> Vec<PathBuf> {
    let ignores = ignore_files(folder);
    let Ok(entries) = std::fs::read_dir(folder) else {
        return vec![];
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension().is_some_and(|x| x == "md")
                && !p
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .starts_with('.')
                && ignored_by(&ignores, p, false).is_none()
        })
        .collect();
    out.sort();
    out
}

/// Every `*.md` under a folder, as a package's or a settings entry's
/// prompts are collected (package-manager.js `collectFiles`).
fn md_files_recursive(folder: &Path) -> Vec<PathBuf> {
    fn go(folder: &Path, depth: usize, ignores: &[(PathBuf, PathBuf)], out: &mut Vec<PathBuf>) {
        let mut ignores = ignores.to_vec();
        ignores.extend(ignore_files(folder));
        let Ok(entries) = std::fs::read_dir(folder) else {
            return;
        };
        let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            if ignored_by(&ignores, &path, path.is_dir()).is_some() {
                continue;
            }
            if path.is_dir() && depth < 8 {
                go(&path, depth + 1, &ignores, out);
            } else if path.is_file() && name.ends_with(".md") {
                out.push(path);
            }
        }
    }
    let mut out = vec![];
    go(folder, 0, &[], &mut out);
    out
}

/// The resources of one kind at one path a manifest or a settings entry
/// names: a file is itself, a folder is collected as that kind
/// (package-manager.js `collectFilesFromPaths`).
fn collect_from_path(rec: &mut Recorder, path: &Path, kind: &str, origin: Origin) -> Vec<PathBuf> {
    if path.is_file() {
        return vec![path.to_owned()];
    }
    if !path.is_dir() {
        return vec![];
    }
    match kind {
        "extensions" => extension_files(rec, path, origin),
        "skills" => skill_files(path, SkillFolder::Plain),
        _ => md_files_recursive(path),
    }
}

/// The paths under `folder` a manifest glob names, files and folders,
/// hidden ones left out (package-manager.js `globSync` with
/// `dot: false`). A leading `./` is dropped, as Pi's own package
/// example writes its globs; a `!` pattern keeps it, and so excludes
/// nothing (that path goes through `enabled_by`, not here).
fn glob_expand(folder: &Path, pattern: &str) -> Vec<PathBuf> {
    let pattern = if pattern.starts_with('!') {
        pattern
    } else {
        pattern.strip_prefix("./").unwrap_or(pattern)
    };
    fn go(at: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(at) else {
            return;
        };
        let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            out.push(path.clone());
            if path.is_dir() && depth < 8 {
                go(&path, depth + 1, out);
            }
        }
    }
    let mut all = vec![];
    go(folder, 0, &mut all);
    let patterns = expand_braces(pattern);
    all.into_iter()
        .filter(|path| {
            path.strip_prefix(folder)
                .is_ok_and(|rel| patterns.iter().any(|p| path_glob(p, &shown(rel))))
        })
        .collect()
}

/// What a manifest's entries for one kind collect, each with whether
/// the manifest's own `!`/`+`/`-` patterns leave it on: plain entries
/// are paths or globs to collect from (package-manager.js
/// `collectFilesFromManifestEntries`, `addManifestEntries`).
fn manifest_files(
    rec: &mut Recorder,
    folder: &Path,
    kind: &str,
    origin: Origin,
    manifest: &Value,
    home: &Path,
) -> Vec<(PathBuf, bool)> {
    let entries = strings(&manifest[kind]);
    let mut out: Vec<PathBuf> = vec![];
    for entry in entries.iter().filter(|e| !e.starts_with(['!', '+', '-'])) {
        let paths = if entry.contains(['*', '?']) {
            glob_expand(folder, entry)
        } else {
            vec![lexical(&folder.join(entry))]
        };
        for path in paths {
            for file in collect_from_path(rec, &path, kind, origin) {
                if !out.contains(&file) {
                    out.push(file);
                }
            }
        }
    }
    out.into_iter()
        .map(|path| {
            let on = enabled_by(&entries, &path, folder, home);
            (path, on)
        })
        .collect()
}

/// What a package folder's own `extensions`, `skills` or `prompts`
/// folder gives (package-manager.js `collectResourceFiles`).
fn convention_files(rec: &mut Recorder, folder: &Path, kind: &str, origin: Origin) -> Vec<PathBuf> {
    match kind {
        "extensions" => extension_files(rec, &folder.join("extensions"), origin),
        "skills" => skill_files(&folder.join("skills"), SkillFolder::Plain),
        _ => md_files_recursive(&folder.join("prompts")),
    }
}

/// Whether a package entry's patterns for one kind leave `path` on:
/// plain patterns are an allowlist, `!pattern` excludes, `+path`
/// forces in and `-path` forces out, in that order; an empty list
/// loads none. With `autoload: false` nothing loads but what a plain
/// pattern or a `+path` names (package-manager.js `applyPatterns`,
/// `applyPackageFilter`).
fn package_pattern_on(
    patterns: &[String],
    autoload_off: bool,
    path: &Path,
    base: &Path,
    home: &Path,
) -> bool {
    if patterns.is_empty() {
        return false;
    }
    let plain: Vec<&str> = patterns
        .iter()
        .filter(|p| !p.starts_with(['!', '+', '-']))
        .map(String::as_str)
        .collect();
    let mut on = if autoload_off {
        !plain.is_empty() && matches_any_pattern(&plain, path, base, home)
    } else {
        plain.is_empty() || matches_any_pattern(&plain, path, base, home)
    };
    let excluded: Vec<&str> = patterns
        .iter()
        .filter_map(|p| p.strip_prefix('!'))
        .collect();
    if matches_any_pattern(&excluded, path, base, home) {
        on = false;
    }
    let forced_in: Vec<&str> = patterns
        .iter()
        .filter_map(|p| p.strip_prefix('+'))
        .collect();
    if matches_any_exact(&forced_in, path, base, home) {
        on = true;
    }
    let forced_out: Vec<&str> = patterns
        .iter()
        .filter_map(|p| p.strip_prefix('-'))
        .collect();
    if matches_any_exact(&forced_out, path, base, home) {
        on = false;
    }
    on
}

/// Whether a package entry's patterns name `path` at all, plain or
/// with a `!`, `+` or `-` prefix. An `autoload: false` entry enters
/// only the files its patterns name; the rest must not compete with
/// the user's entry for the same package.
fn package_pattern_names(patterns: &[String], path: &Path, base: &Path, home: &Path) -> bool {
    let globs: Vec<&str> = patterns
        .iter()
        .map(|p| p.strip_prefix('!').unwrap_or(p))
        .filter(|p| !p.starts_with(['+', '-']))
        .collect();
    if matches_any_pattern(&globs, path, base, home) {
        return true;
    }
    let exact: Vec<&str> = patterns
        .iter()
        .filter_map(|p| p.strip_prefix(['+', '-']))
        .collect();
    matches_any_exact(&exact, path, base, home)
}

/// The resources of one package folder, as its entry in `file` reads it
/// (package-manager.js `collectPackageResources`): an entry with
/// filters for a kind, or with `autoload: false`, loads only what it
/// names from what the manifest or the convention folder gives; an
/// entry with no filter for a kind takes the manifest's entries for
/// it, else the convention folder; a plain entry takes only what the
/// manifest names when there is a manifest. A local folder with no
/// manifest and no convention folder loads its `index.ts`/`index.js`
/// as an extension, and one with a `skills` folder does not.
#[allow(clippy::too_many_arguments)]
fn package_resources(
    rec: &mut Recorder,
    folder: &Path,
    origin: Origin,
    entry: &Value,
    file: &Path,
    local: bool,
    home: &Path,
    out: &mut Resources,
) {
    let manifest = pi_manifest(rec, folder, origin);
    let no_manifest = Value::Null;
    let manifest_value = manifest.as_ref().unwrap_or(&no_manifest);
    let autoload_off = entry["autoload"] == Value::Bool(false);
    let manifest_why = format!(
        "switched off by the package manifest in {}",
        shown(&folder.join("package.json"))
    );
    let entry_why = format!("switched off by the package entry in {}", shown(file));
    for kind in ["extensions", "skills", "prompts"] {
        let patterns = entry.get(kind).filter(|v| v.is_array()).map(strings);
        let named = manifest
            .as_ref()
            .is_some_and(|m| m.get(kind).is_some_and(Value::is_array));
        let named_any = manifest
            .as_ref()
            .is_some_and(|m| !strings(&m[kind]).is_empty());
        // Each file, why it is off when it is, and whether this entry
        // enters it. An `autoload: false` entry enters only the files
        // its patterns name; the rest are shown off only when nothing
        // entered gives them, so they never switch the user's package
        // off.
        let mut found: Vec<(PathBuf, Option<String>, bool)> = vec![];
        if let Some(patterns) = &patterns {
            // What there is to filter: the manifest's own, its patterns
            // applied, else the convention folder
            // (`collectManifestFiles`).
            let all: Vec<PathBuf> = if named_any {
                manifest_files(rec, folder, kind, origin, manifest_value, home)
                    .into_iter()
                    .filter(|(_, on)| *on)
                    .map(|(path, _)| path)
                    .collect()
            } else {
                convention_files(rec, folder, kind, origin)
            };
            for path in all {
                let on = package_pattern_on(patterns, autoload_off, &path, folder, home);
                let entered = !autoload_off || package_pattern_names(patterns, &path, folder, home);
                found.push((path, (!on).then(|| entry_why.clone()), entered));
            }
        } else if autoload_off {
            let all: Vec<PathBuf> = if named_any {
                manifest_files(rec, folder, kind, origin, manifest_value, home)
                    .into_iter()
                    .filter(|(_, on)| *on)
                    .map(|(path, _)| path)
                    .collect()
            } else {
                convention_files(rec, folder, kind, origin)
            };
            for path in all {
                found.push((path, Some(entry_why.clone()), false));
            }
        } else if entry.is_object() {
            if named {
                for (path, on) in manifest_files(rec, folder, kind, origin, manifest_value, home) {
                    found.push((path, (!on).then(|| manifest_why.clone()), true));
                }
            } else {
                for path in convention_files(rec, folder, kind, origin) {
                    found.push((path, None, true));
                }
            }
        } else if let Some(manifest) = &manifest {
            if named {
                for (path, on) in manifest_files(rec, folder, kind, origin, manifest, home) {
                    found.push((path, (!on).then(|| manifest_why.clone()), true));
                }
            }
        } else {
            for path in convention_files(rec, folder, kind, origin) {
                found.push((path, None, true));
            }
        }
        for (path, off_why, entered) in found {
            let mut r = Resource::new(path, origin);
            r.entered = entered;
            let r = match off_why {
                Some(why) => r.off(why),
                None => r,
            };
            match kind {
                "extensions" => out.extensions.push(r),
                "skills" => out.skills.push(r),
                _ => out.prompts.push(r),
            }
        }
    }
    if local
        && !entry.is_object()
        && manifest.is_none()
        && !["extensions", "skills", "prompts", "themes"]
            .iter()
            .any(|kind| folder.join(kind).is_dir())
        && let Some(index) = ["index.ts", "index.js"]
            .iter()
            .map(|n| folder.join(n))
            .find(|p| p.is_file())
    {
        out.extensions.push(Resource::new(index, origin));
    }
}

/// A package source with any credentials taken out, for a note.
fn shown_source(source: &str) -> String {
    match source.split_once("://") {
        Some((scheme, rest)) => match rest.split_once('@') {
            Some((_, host)) => format!("{scheme}://{host}"),
            None => source.to_owned(),
        },
        None => source.to_owned(),
    }
}

/// An `npm:` source's name without its version: the version goes after
/// the last `@` that is not the first character, so a scoped name keeps
/// its scope.
fn npm_name(source: &str) -> Option<&str> {
    let name = source.strip_prefix("npm:")?;
    Some(match name.rfind('@') {
        Some(at) if at > 0 => &name[..at],
        _ => name,
    })
}

/// A git source's host and path, without its scheme, user or ref: where
/// it is installed under `git/`, and what makes two spellings of it one
/// package (package-manager.js `getPackageIdentity`).
fn git_path(source: &str) -> Option<String> {
    let rest = source
        .strip_prefix("git:")
        .or_else(|| (source.contains("://") || source.starts_with("git@")).then_some(source))?;
    let rest = rest.split('#').next().unwrap_or(rest);
    let rest = rest
        .strip_prefix("https://")
        .or_else(|| rest.strip_prefix("http://"))
        .or_else(|| rest.strip_prefix("ssh://"))
        .or_else(|| rest.strip_prefix("git://"))
        .unwrap_or(rest);
    let rest = match rest.split_once('@') {
        // A user before the host (`git@github.com/u/p`), not a ref
        // after the path (`u/p@v1`).
        Some((before, after)) if !before.contains('/') => after,
        _ => rest,
    };
    let rest = rest.replacen(':', "/", 1);
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    // A ref after the last segment: `u/p@v1`.
    let rest = match rest.rfind('@') {
        Some(at) if rest[..at].contains('/') => &rest[..at],
        _ => rest,
    };
    Some(rest.to_owned())
}

/// What makes two package entries the same package, version and ref
/// aside: an npm name, a git host and path, or a local path resolved
/// from its settings file's folder (package-manager.js
/// `getPackageIdentity`, `dedupePackages`).
fn package_identity(
    roots: &Roots,
    agent: &Path,
    dir: &Path,
    source: &str,
    project: bool,
) -> String {
    if let Some(name) = npm_name(source) {
        return format!("npm:{name}");
    }
    if let Some(rest) = git_path(source) {
        return format!("git:{rest}");
    }
    let base = if project {
        dir.join(".pi")
    } else {
        agent.to_owned()
    };
    let path = expand(roots, source);
    let path = if path.is_absolute() {
        path
    } else {
        base.join(&path)
    };
    if path.exists() {
        return format!("local:{}", shown(&canonical(&path)));
    }
    let mut clean = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                clean.pop();
            }
            other => clean.push(other.as_os_str()),
        }
    }
    format!("local:{}", shown(&clean))
}

/// Where an installed package is, or the file it is: a local path as
/// written, an `npm:` source under `npm/node_modules` (a user package
/// also in npm's global folder), a `git:` source under
/// `git/<host>/<path>` (package-manager.js). Nothing is fetched.
fn package_at(
    roots: &Roots,
    agent: &Path,
    dir: &Path,
    source: &str,
    project: bool,
) -> Option<PathBuf> {
    let base = if project {
        dir.join(".pi")
    } else {
        agent.to_owned()
    };
    if let Some(name) = npm_name(source) {
        let path = base.join("npm/node_modules").join(name);
        if path.is_dir() {
            return Some(path);
        }
        if !project {
            for global in [
                roots.home.dir.join(".npm-global/lib/node_modules"),
                PathBuf::from("/usr/local/lib/node_modules"),
                PathBuf::from("/opt/homebrew/lib/node_modules"),
            ] {
                let path = global.join(name);
                if path.is_dir() {
                    return Some(path);
                }
            }
        }
        return None;
    }
    if let Some(rest) = git_path(source) {
        let path = base.join("git").join(&rest);
        return path.is_dir().then_some(path);
    }
    let path = expand(roots, source);
    let path = if path.is_absolute() {
        path
    } else {
        base.join(&path)
    };
    path.exists().then_some(path)
}

fn extend(out: &mut Resources, other: Resources) {
    out.skills.extend(other.skills);
    out.extensions.extend(other.extensions);
    out.prompts.extend(other.prompts);
}

/// A project's resources wait for trust: shown off, shadowing nothing.
/// None is entered, one a pattern already switches off included, as
/// the project's settings are not read at all while it waits. One a
/// pattern already switches off keeps that nearer reason.
fn gate(resources: &mut Resources, trust: &Trust) {
    if trust.trusted() {
        return;
    }
    for list in [
        &mut resources.skills,
        &mut resources.extensions,
        &mut resources.prompts,
    ] {
        for r in list.iter_mut() {
            r.entered = false;
            if r.on {
                r.on = false;
                r.off_why = Some(trust.waits());
                r.basis = trust.basis();
                r.modes = trust.modes();
            }
        }
    }
}

/// What one settings file's own `extensions`, `skills` and `prompts`
/// entries find, switched by that file's patterns.
fn settings_entries(
    rec: &mut Recorder,
    roots: &Roots,
    settings: &Value,
    file: &Path,
    base: &Path,
    origin: Origin,
) -> Resources {
    let mut out = Resources::default();
    for kind in ["extensions", "skills", "prompts"] {
        let entries = entries_of(settings, kind);
        let (plain, filters) = split_entries(&entries);
        for written in plain {
            let path = expand(roots, written);
            let path = if path.is_absolute() {
                path
            } else {
                base.join(&path)
            };
            let found: Vec<PathBuf> = if path.is_dir() {
                match kind {
                    "extensions" => extension_files(rec, &path, origin),
                    "skills" => skill_files(&path, SkillFolder::Plain),
                    _ => md_files_recursive(&path),
                }
            } else if path.is_file() {
                vec![path]
            } else {
                vec![]
            };
            for path in found {
                let mut r = Resource::new(path.clone(), origin);
                if (!filters.is_empty()
                    && !matches_any_pattern(&filters, &path, base, &roots.home.dir))
                    || !enabled_by(&entries, &path, base, &roots.home.dir)
                {
                    r = r.off(format!(
                        "switched off by a settings pattern in {}",
                        shown(file)
                    ));
                }
                match kind {
                    "extensions" => out.extensions.push(r),
                    "skills" => out.skills.push(r),
                    _ => out.prompts.push(r),
                }
            }
        }
    }
    out
}

/// Resources found on disk in one folder, switched by one settings
/// file's patterns measured from `base`. Each folder has its own base:
/// `.agents/skills` patterns are relative to that `.agents` folder
/// (package-manager.js).
fn found(
    paths: Vec<PathBuf>,
    origin: Origin,
    entries: &[String],
    file: &Path,
    base: &Path,
    home: &Path,
) -> Vec<Resource> {
    paths
        .into_iter()
        .map(|path| {
            let r = Resource::new(path.clone(), origin);
            if enabled_by(entries, &path, base, home) {
                r
            } else {
                r.off(format!(
                    "switched off by a settings pattern in {}",
                    shown(file)
                ))
            }
        })
        .collect()
}

/// The packages one settings file names, and their identities. A
/// package that is not installed where Pi would put it is noted by its
/// entry and the settings file, and nothing is fetched; one the other
/// settings file already gives, by identity in `skip`, is left out. A
/// project entry with `autoload: false` selects from the user's
/// installed package of the same identity, in `fallback`, rather than
/// a project copy of its own.
#[allow(clippy::too_many_arguments)]
fn packages(
    rec: &mut Recorder,
    roots: &Roots,
    agent: &Path,
    dir: &Path,
    settings: &Value,
    file: &Path,
    origin: Origin,
    project: bool,
    skip: &BTreeSet<String>,
    fallback: &std::collections::BTreeMap<String, PathBuf>,
) -> (Resources, BTreeSet<String>) {
    let mut out = Resources::default();
    let mut identities = BTreeSet::new();
    for entry in settings["packages"].as_array().into_iter().flatten() {
        let source = entry
            .as_str()
            .or_else(|| entry["source"].as_str())
            .unwrap_or_default();
        if source.is_empty() {
            continue;
        }
        let identity = package_identity(roots, agent, dir, source, project);
        if skip.contains(&identity) || !identities.insert(identity.clone()) {
            continue;
        }
        let autoload_off = entry["autoload"] == Value::Bool(false);
        let located = package_at(roots, agent, dir, source, project).or_else(|| {
            autoload_off
                .then(|| fallback.get(&identity).cloned())
                .flatten()
        });
        match located {
            Some(path) if path.is_file() => {
                // A path to a file loads it as an extension, whatever
                // its entry's filter or `autoload: false` says: Pi
                // ignores filters on a one-file package
                // (package-manager.js).
                out.extensions.push(Resource::new(path, origin));
            }
            Some(folder) => {
                let local = npm_name(source).is_none() && git_path(source).is_none();
                let mut found = Resources::default();
                package_resources(
                    rec,
                    &folder,
                    origin,
                    entry,
                    file,
                    local,
                    &roots.home.dir,
                    &mut found,
                );
                extend(&mut out, found);
            }
            None => rec.notes.push(format!(
                "The package {} named in {} is not installed where Pi would put it; its resources are not shown",
                shown_source(source),
                shown(file)
            )),
        }
    }
    (out, identities)
}

#[allow(clippy::too_many_arguments)]
fn resources(
    rec: &mut Recorder,
    roots: &Roots,
    agent: &Path,
    dir: &Path,
    root: Option<&Path>,
    global_file: &Path,
    global: &Value,
    project_file: &Path,
    project: &Value,
    trust: &Trust,
) -> Resources {
    let mut out = Resources::default();
    let project_base = dir.join(".pi");
    // Pi's order (package-manager.js): project settings entries,
    // project folders, user settings entries, user folders, then
    // packages last.
    let mut project_entries = settings_entries(
        rec,
        roots,
        project,
        project_file,
        &project_base,
        Origin::Project,
    );
    gate(&mut project_entries, trust);
    extend(&mut out, project_entries);

    // Project folders: `.pi`'s own, and `.agents/skills` from the
    // folder up to the repository root, or to the filesystem root
    // outside one, home's own aside.
    let mut project_folders = Resources::default();
    project_folders.extensions.extend(found(
        extension_files(rec, &project_base.join("extensions"), Origin::Project),
        Origin::Project,
        &entries_of(project, "extensions"),
        project_file,
        &project_base,
        &roots.home.dir,
    ));
    project_folders.skills.extend(found(
        skill_files(&project_base.join("skills"), SkillFolder::Plain),
        Origin::Project,
        &entries_of(project, "skills"),
        project_file,
        &project_base,
        &roots.home.dir,
    ));
    let home_agents = canonical(&roots.home.dir.join(".agents/skills"));
    let mut d = dir.to_owned();
    loop {
        let folder = d.join(".agents/skills");
        if folder.is_dir() && canonical(&folder) != home_agents {
            project_folders.skills.extend(found(
                skill_files(&folder, SkillFolder::Agents),
                Origin::Project,
                &entries_of(project, "skills"),
                project_file,
                &d.join(".agents"),
                &roots.home.dir,
            ));
        }
        if Some(d.as_path()) == root || d.parent().is_none() {
            break;
        }
        d = d.parent().map(Path::to_owned).unwrap_or_default();
    }
    project_folders.prompts.extend(found(
        md_files(&project_base.join("prompts")),
        Origin::Project,
        &entries_of(project, "prompts"),
        project_file,
        &project_base,
        &roots.home.dir,
    ));
    gate(&mut project_folders, trust);
    extend(&mut out, project_folders);

    // User settings entries, then user folders.
    extend(
        &mut out,
        settings_entries(rec, roots, global, global_file, agent, Origin::User),
    );
    out.extensions.extend(found(
        extension_files(rec, &agent.join("extensions"), Origin::User),
        Origin::User,
        &entries_of(global, "extensions"),
        global_file,
        agent,
        &roots.home.dir,
    ));
    out.skills.extend(found(
        skill_files(&agent.join("skills"), SkillFolder::Plain),
        Origin::User,
        &entries_of(global, "skills"),
        global_file,
        agent,
        &roots.home.dir,
    ));
    out.skills.extend(found(
        skill_files(&roots.home.dir.join(".agents/skills"), SkillFolder::Agents),
        Origin::User,
        &entries_of(global, "skills"),
        global_file,
        &roots.home.dir.join(".agents"),
        &roots.home.dir,
    ));
    out.prompts.extend(found(
        md_files(&agent.join("prompts")),
        Origin::User,
        &entries_of(global, "prompts"),
        global_file,
        agent,
        &roots.home.dir,
    ));

    // Packages last. The same package in both settings files counts
    // once by identity, version aside, the project's, when the project
    // is trusted; untrusted, the user's own still loads. A project
    // entry with `autoload: false` only selects from the user's
    // package, so the user's still loads as its own entry says, and
    // the selection is read from the user's installed copy.
    let mut fallback: std::collections::BTreeMap<String, PathBuf> = Default::default();
    for entry in global["packages"].as_array().into_iter().flatten() {
        let source = entry
            .as_str()
            .or_else(|| entry["source"].as_str())
            .unwrap_or_default();
        if !source.is_empty()
            && let Some(path) = package_at(roots, agent, dir, source, false)
        {
            fallback.insert(package_identity(roots, agent, dir, source, false), path);
        }
    }
    let (mut project_packages, _) = packages(
        rec,
        roots,
        agent,
        dir,
        project,
        project_file,
        Origin::Project,
        true,
        &BTreeSet::new(),
        &fallback,
    );
    gate(&mut project_packages, trust);
    extend(&mut out, project_packages);
    let skip: BTreeSet<String> = if trust.trusted() {
        project["packages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| entry["autoload"] != Value::Bool(false))
            .filter_map(|entry| {
                entry
                    .as_str()
                    .or_else(|| entry["source"].as_str())
                    .filter(|source| !source.is_empty())
                    .map(|source| package_identity(roots, agent, dir, source, true))
            })
            .collect()
    } else {
        BTreeSet::new()
    };
    let (user_packages, _) = packages(
        rec,
        roots,
        agent,
        dir,
        global,
        global_file,
        Origin::User,
        false,
        &skip,
        &Default::default(),
    );
    extend(&mut out, user_packages);

    // The same file found twice is one resource: the first entry for
    // it wins, on or off, so what a project switches off for itself
    // stays off though the user's folder also gives it
    // (package-manager.js `addResource`, `toResolvedPaths`). What was
    // never entered — waiting for trust, or unnamed by an
    // `autoload: false` entry — holds no place: the user's skill
    // linked to the project's own loads through the user's folder
    // while the project waits for trust, and is shown off only when
    // nothing entered gives the file.
    for list in [&mut out.skills, &mut out.extensions, &mut out.prompts] {
        let entered: BTreeSet<String> = list
            .iter()
            .filter(|r| r.entered)
            .map(|r| shown(&canonical(&r.path)))
            .collect();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        list.retain(|r| {
            let real = shown(&canonical(&r.path));
            (r.entered || !entered.contains(&real)) && seen.insert(real)
        });
    }
    out
}

fn skills(resources: &[Resource]) -> Vec<SeenSkill> {
    let mut out: Vec<SeenSkill> = vec![];
    for r in resources {
        // A skill with no name in its front matter takes its folder's
        // name, a loose `.md` file's folder included (skills.js).
        let folder = r
            .path
            .parent()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let text = match super::reading::text(&r.path) {
            Ok(text) => text,
            Err(why) => {
                out.extend(super::unread_skill(&r.path, r.origin, &folder, &why));
                continue;
            }
        };
        // What Pi cannot read is no skill; its name is told all the same.
        let strict = front::front(&text, front::Of::PiSkill);
        let refused = strict == Err(front::Unread::Refused);
        let long = strict == Err(front::Unread::Long);
        let front = strict.unwrap_or_else(|why| match why {
            front::Unread::Refused => front_matter(&text),
            front::Unread::Long => BTreeMap::new(),
        });
        let name = front
            .get("name")
            .filter(|n| !n.is_empty())
            .cloned()
            .unwrap_or(folder);
        let description = front.get("description").cloned().unwrap_or_default();
        // A `.md` file other than `SKILL.md` with no description is not
        // a skill at all (skills.js).
        let loose = r.path.file_name().is_some_and(|n| n != "SKILL.md");
        if loose && !long && (refused || description.trim().is_empty()) {
            continue;
        }
        let mut s = SeenSkill {
            name,
            description: description.clone(),
            path: shown(&r.path),
            target: r.path.parent().and_then(target).map(|p| shown(&p)),
            origin: r.origin,
            load: Load::Start,
            why: None,
            basis: Some(r.basis),
            modes: r.modes.clone(),
        };
        if !r.on {
            s.load = Load::Off;
            s.why = r.off_why.clone();
        } else if long {
            s.load = Load::Off;
            s.why = Some(front::LONG.into());
            s.basis = Some(Basis::Unknown);
        } else if description.trim().is_empty() {
            // A skill with no description does not load (skills.js).
            s.load = Load::Off;
            s.why = Some("it has no description, so Pi does not load it".into());
        } else if refused {
            s.load = Load::Off;
            s.why = Some("Pi cannot read its front matter as YAML, so it does not load it (a line of text with a colon in it, for one, has to be in quotes)".into());
        } else if front.get("disable-model-invocation").map(String::as_str) == Some("true") {
            s.why = Some("left out of the prompt; only when asked for by name".into());
        }
        out.push(s);
    }
    // The first skill of a name wins (skills.js `loadSkills`).
    let mut seen_names: Vec<(String, String)> = vec![];
    for s in &mut out {
        if s.load == Load::Off {
            continue;
        }
        if let Some((_, first)) = seen_names.iter().find(|(n, _)| *n == s.name) {
            s.load = Load::Off;
            s.why = Some(format!("shadowed by {first}"));
        } else {
            seen_names.push((s.name.clone(), s.path.clone()));
        }
    }
    out
}

/// The events an extension's text names in `.on("…")`, in the order
/// they come. Reading the text is all a reader may do: the extension
/// is code, and running it is starting the harness.
fn extension_events(text: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for (at, _) in text.match_indices(".on(") {
        let rest = text[at + 4..].trim_start();
        let Some(quote) = rest.chars().next().filter(|c| *c == '"' || *c == '\'') else {
            continue;
        };
        let Some(end) = rest[1..].find(quote) else {
            continue;
        };
        let event = &rest[1..1 + end];
        if !event.is_empty()
            && event.chars().all(|c| c.is_ascii_lowercase() || c == '_')
            && !out.iter().any(|e| e == event)
        {
            out.push(event.to_owned());
        }
    }
    out
}

fn hooks(resources: &[Resource]) -> Vec<Hook> {
    let mut out = vec![];
    for r in resources {
        let text = super::reading::text(&r.path).unwrap_or_default();
        let events = extension_events(&text);
        // No note on an extension that is on: registering a tool is
        // what most extensions are for, and a note there reads as
        // needing the user. What it registers is in its text, and the
        // events it handles are the rows themselves.
        let note = if r.on { None } else { r.off_why.clone() };
        let events = if events.is_empty() {
            vec!["extension".to_owned()]
        } else {
            events
        };
        for (i, event) in events.into_iter().enumerate() {
            out.push(Hook {
                event: event.clone(),
                matcher: None,
                kind: "extension".into(),
                run: shown(&r.path),
                timeout: None,
                status: None,
                file: shown(&r.path),
                origin: r.origin,
                on: r.on,
                note: note.clone(),
                at: HookAt {
                    event,
                    group: 0,
                    index: i,
                    ..HookAt::default()
                },
                basis: Some(r.basis),
                modes: r.modes.clone(),
            });
        }
    }
    out
}

/// Every setting each file makes, opened down to its values. The
/// project's wins where it loads; objects merge all the way down, and
/// `skills`, `extensions`, `prompts` and `packages` are read from each
/// file on its own, so neither list overrides the other. A project
/// `defaultTools` of only `+name`/`-name` entries is added to the
/// user's (settings-manager.js, package-manager.js).
fn settings(
    global_file: &Path,
    global: &Value,
    project_file: &Path,
    project: &Value,
    trust: &Trust,
) -> Vec<Setting> {
    let mut out: Vec<Setting> = vec![];
    for (file, origin, value) in [
        (global_file, Origin::User, global),
        (project_file, Origin::Project, project),
    ] {
        for (key, v) in leaves(value) {
            if key.is_empty() {
                continue;
            }
            // `sessionDir` is read before trust resolves, so Pi can
            // locate sessions; the rest wait.
            let why = (origin == Origin::Project && !trust.trusted() && key != "sessionDir")
                .then(|| trust.waits());
            out.push(Setting {
                key,
                value: v,
                file: shown(file),
                origin,
                overridden: false,
                why,
                basis: Some(if origin == Origin::Project {
                    trust.basis()
                } else {
                    Basis::Inferred
                }),
                modes: if origin == Origin::Project {
                    trust.modes()
                } else {
                    vec![]
                },
            });
        }
    }
    let project_default_tools_add = project["defaultTools"].as_array().is_some_and(|a| {
        !a.is_empty()
            && a.iter()
                .all(|x| x.as_str().is_some_and(|s| s.starts_with(['+', '-'])))
    });
    let n = out.len();
    for i in 0..n {
        if out[i].why.is_some()
            || matches!(
                out[i].key.as_str(),
                "skills" | "extensions" | "prompts" | "packages"
            )
            // The old object form of those lists, converted on reading.
            || ["skills.", "extensions.", "prompts.", "packages."]
                .iter()
                .any(|p| out[i].key.starts_with(p))
            || (out[i].key == "defaultTools" && project_default_tools_add)
        {
            continue;
        }
        out[i].overridden = out[i + 1..]
            .iter()
            .any(|s| s.key == out[i].key && s.why.is_none());
    }
    out
}

/// Whether `-builtin:mcp` in `extensions` switches MCP off, and the
/// file that says so. The project's list counts only when trusted
/// (package-manager.js).
fn mcp_switched_off(
    global_file: &Path,
    global: &Value,
    project_file: &Path,
    project: &Value,
    trust: &Trust,
) -> Option<String> {
    let mut off = None;
    let mut lists = vec![(global_file, entries_of(global, "extensions"))];
    if trust.trusted() {
        lists.push((project_file, entries_of(project, "extensions")));
    }
    for (file, entries) in lists {
        for entry in entries {
            match entry.as_str() {
                "-builtin:mcp" => off = Some(shown(file)),
                "+builtin:mcp" => off = None,
                _ => {}
            }
        }
    }
    off
}

/// What is wrong with the fields a server's entry and a project's override
/// share (core/mcp-servers.js, pi-mcp's `validateBaseFields`).
fn misfit(v: &Value) -> Option<String> {
    let exposure = |v: &Value| {
        let known = [
            "codemode",
            "codemode-deferred",
            "deferred",
            "direct",
            "hidden",
        ];
        v.as_str().is_some_and(|word| known.contains(&word))
    };
    let good = |key: &str| match (v.get(key), key) {
        (None, _) => true,
        (Some(v), "enabled") => v.is_boolean(),
        (Some(v), "protocol") => v == "auto" || v == "2026-07-28",
        (Some(v), "description") => v.is_string(),
        (Some(v), "timeout") => v.as_f64().is_some_and(|seconds| seconds > 0.0),
        (Some(v), "exposure") => exposure(v),
        (Some(v), _) => v.as_object().is_some_and(|map| map.values().all(exposure)),
    };
    const SHARED: &[&str] = &[
        "enabled",
        "protocol",
        "description",
        "timeout",
        "exposure",
        "toolExposure",
    ];
    let wrong = SHARED.iter().find(|key| !good(key))?;
    Some(format!("its {wrong} is not one Pi takes"))
}

/// Whether Pi takes this address for one on this machine.
fn is_here(address: &url::Url) -> bool {
    let here = ["localhost", "127.0.0.1", "[::1]"];
    address.host_str().is_some_and(|host| here.contains(&host))
}

/// The key in a server's `oauth` that Pi refuses it for (pi-mcp's
/// `validateOAuth`; core/mcp-servers.js for where `cimd` may lead back to).
fn oauth_misfit(oauth: &Value) -> Option<&'static str> {
    let said = |key: &str| oauth.get(key);
    let address = |v: &Value| url::Url::parse(v.as_str()?).ok();
    for key in ["clientId", "clientSecret", "scope"] {
        if said(key).is_some_and(|v| !v.is_string()) {
            return Some(key);
        }
    }
    let port = said("callbackPort").map(|v| v.as_f64().unwrap_or(0.0));
    if port.is_some_and(|port| port.fract() != 0.0 || !(1.0..=65535.0).contains(&port)) {
        return Some("callbackPort");
    }
    let back = said("callbackUrl").map(address);
    if let Some(back) = &back {
        let fits = |to: &url::Url| {
            to.scheme() == "http"
                && is_here(to)
                && to.query().unwrap_or_default().is_empty()
                && to.fragment().unwrap_or_default().is_empty()
                && (to
                    .port()
                    .is_none_or(|own| port.is_none_or(|port| port == f64::from(own))))
        };
        if !back.as_ref().is_some_and(fits) {
            return Some("callbackUrl");
        }
    }
    let named = |v: &Value| v.as_str().is_some_and(|name| !name.trim().is_empty());
    if said("clientName").is_some_and(|v| !named(v)) {
        return Some("clientName");
    }
    let registers = said("clientRegistration").map(|v| v.as_str().unwrap_or_default());
    let documented = || {
        said("clientId").is_none()
            && said("clientName").is_none()
            && back
                .as_ref()
                .and_then(Option::as_ref)
                .is_none_or(|to| to.host_str() != Some("[::1]") && to.path() == "/callback")
    };
    match registers {
        None | Some("auto" | "dcr") => {}
        Some("cimd") if documented() => {}
        Some(_) => return Some("clientRegistration"),
    }
    let safe = |to: url::Url| to.scheme() == "https" || to.scheme() == "http" && is_here(&to);
    let wrong = |v: &Value| !address(v).is_some_and(safe);
    said("authServerMetadataUrl")
        .is_some_and(wrong)
        .then_some("authServerMetadataUrl")
}

/// Why Pi leaves out the server `name` of `file`, which a file of the user's
/// and one of the project's have to pass alike (extensions/mcp/config.js,
/// pi-mcp's `validateMcpServerConfig`, and for `auth` and the exposures Pi's
/// own in core/mcp-servers.js).
fn refused(name: &str, v: &Value, file: &Path) -> Option<String> {
    let file = shown(file);
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-';
    if name.is_empty() || !name.chars().all(plain) {
        return Some("Pi does not accept this server name".into());
    }
    if !v.is_object() {
        return Some(format!("its entry in {file} is not a table"));
    }
    if let Some(wrong) = misfit(v) {
        return Some(format!("{wrong}, in {file}"));
    }
    let kind = match v.get("type") {
        None => "",
        Some(kind) => kind.as_str().unwrap_or("?"),
    };
    if !["", "stdio", "http", "streamable-http"].contains(&kind) {
        return Some(format!(
            "the type in {file} is not one Pi's MCP client accepts"
        ));
    }
    let words = |key: &str| {
        let table = |v: &Value| {
            v.as_object()
                .is_some_and(|m| m.values().all(Value::is_string))
        };
        v.get(key).is_none_or(table)
    };
    let not = |key: &str, what: &str| Some(format!("{key} in {file} is not {what}"));
    if let Some(url) = v["url"].as_str().filter(|_| kind != "stdio") {
        // As Pi's own `URL`: `${NAME}` is not filled in before it is read.
        let address = url::Url::parse(url).ok();
        let Some(address) = address.filter(|a| ["http", "https"].contains(&a.scheme())) else {
            return not("url", "an http or https address");
        };
        if !words("headers") {
            return not("headers", "a table of texts");
        }
        if let Some(oauth) = v.get("oauth") {
            if !oauth.is_object() {
                return not("oauth", "a table");
            }
            if let Some(key) = oauth_misfit(oauth) {
                return Some(format!("oauth.{key} in {file} is not one Pi takes"));
            }
        }
        let provider = |auth: &Value| auth["provider"].as_str().is_some_and(|p| !p.is_empty());
        if v.get("auth").is_some_and(|auth| !provider(auth)) {
            return Some(format!("auth in {file} names no provider"));
        }
        if v.get("auth").is_some() && address.scheme() != "https" && !is_here(&address) {
            return Some(format!(
                "auth in {file} needs an https address, or one on this machine"
            ));
        }
        return None;
    }
    if !v["command"].is_string() || !["", "stdio"].contains(&kind) {
        return Some(format!(
            "no command or url in {file} that goes with its type"
        ));
    }
    let list = |v: &Value| v.as_array().is_some_and(|l| l.iter().all(Value::is_string));
    if !v.get("args").is_none_or(list) {
        return not("args", "a list of texts");
    }
    if !words("env") {
        return not("env", "a table of texts");
    }
    if v.get("cwd").is_some_and(|cwd| !cwd.is_string()) {
        return not("cwd", "a text");
    }
    None
}

/// The server Pi already has whose tools would go by the same name: `-` and
/// `_` are one there. `taken` holds what Pi took before this one: on, or
/// switched off by an override (`overridden`), which keeps its name.
fn clash(name: &str, taken: &[Server], overridden: &[(String, bool, bool)]) -> Option<String> {
    let known = |name: &str| name.replace('-', "_");
    let has = |s: &Server| s.on || overridden.iter().any(|(changed, ..)| *changed == s.name);
    let first = taken
        .iter()
        .find(|s| has(s) && s.name != name && known(&s.name) == known(name))?;
    Some(format!(
        "its name is the same to Pi as {}, in {}",
        first.name, first.file
    ))
}

#[allow(clippy::too_many_arguments)]
fn servers(
    rec: &mut Recorder,
    agent: &Path,
    dir: &Path,
    global_file: &Path,
    global: &Value,
    project_file: &Path,
    project: &Value,
    trust: &Trust,
) -> Vec<Server> {
    let user_file = agent.join("mcp.json");
    let project_mcp = dir.join(".pi/mcp.json");
    rec.record(&user_file, Origin::User, false, true);
    rec.record(&project_mcp, Origin::Project, false, true);
    let user = rec
        .json(&user_file, Origin::User, false)
        .unwrap_or(Value::Null);
    let project_servers = rec
        .json(&project_mcp, Origin::Project, false)
        .unwrap_or(Value::Null);
    let switched_off = mcp_switched_off(global_file, global, project_file, project, trust);

    let make = |name: &str, v: &Value, file: &Path, origin: Origin, why: Option<String>| Server {
        name: name.to_owned(),
        run: super::claude::server_run(v),
        file: shown(file),
        origin,
        on: why.is_none(),
        why,
        basis: Some(Basis::Inferred),
        modes: vec![],
    };
    let entries = |of: &Value| of["mcpServers"].as_object().cloned().unwrap_or_default();
    let mut out: Vec<Server> = vec![];
    // User servers a project override changed: their own `enabled`
    // and `exposure` no longer decide.
    let mut overridden: Vec<(String, bool, bool)> = vec![];
    for (name, v) in &entries(&user) {
        let why = refused(name, v, &user_file).or_else(|| clash(name, &out, &overridden));
        out.push(make(name, v, &user_file, Origin::User, why));
    }
    // A project entry with a command, url or type replaces the user's
    // of the same name; one with only `enabled`, `exposure` or
    // `toolExposure` changes the user's and keeps the rest. One that Pi
    // refuses leaves the user's as it is. Untrusted, none of it happens
    // and the entry waits (extensions/mcp/config.js).
    for (name, v) in &entries(&project_servers) {
        if !trust.trusted() {
            let mut s = make(name, v, &project_mcp, Origin::Project, Some(trust.waits()));
            s.basis = Some(trust.basis());
            s.modes = trust.modes();
            out.push(s);
            continue;
        }
        let override_only = v.is_object()
            && ["command", "url", "type"]
                .iter()
                .all(|key| v.get(*key).is_none());
        if override_only {
            let extra = v.as_object().is_some_and(|map| {
                map.keys()
                    .any(|k| !matches!(k.as_str(), "enabled" | "exposure" | "toolExposure"))
            });
            let base = out
                .iter_mut()
                .find(|s| s.name == *name && s.origin == Origin::User && s.on);
            let Some(s) = base else {
                let why = format!(
                    "an override in {} with no user server of this name to change",
                    shown(&project_mcp)
                );
                out.push(make(name, v, &project_mcp, Origin::Project, Some(why)));
                continue;
            };
            let wrong = if extra {
                Some("it sets more than enabled, exposure or toolExposure".to_owned())
            } else {
                misfit(v)
            };
            if let Some(wrong) = wrong {
                // Refused whole, and the user's server stands.
                rec.notes.push(format!(
                    "The project override for {name} in {} is refused because {wrong}; the user's server stands",
                    shown(&project_mcp)
                ));
                continue;
            }
            overridden.push((
                name.clone(),
                v.get("enabled").is_some(),
                v.get("exposure").is_some(),
            ));
            let mut notes: Vec<String> = vec![];
            if let Some(enabled) = v["enabled"].as_bool() {
                s.on = enabled;
                notes.push(format!(
                    "switched {} for this project",
                    if enabled { "on" } else { "off" }
                ));
            }
            if let Some(exposure) = v["exposure"].as_str() {
                notes.push(format!("exposure {exposure} for this project"));
                if exposure == "hidden" {
                    s.on = false;
                } else if v["enabled"] != Value::Bool(false) {
                    s.on = true;
                }
            }
            if v.get("toolExposure").is_some() {
                notes.push("tool exposure set for this project".into());
            }
            if !notes.is_empty() {
                s.why = Some(format!("{} by {}", notes.join("; "), shown(&project_mcp)));
            }
            continue;
        }
        let why = refused(name, v, &project_mcp)
            .or_else(|| clash(name, &out, &overridden))
            .or_else(|| {
                (v["url"].is_string() && v.get("auth").is_some_and(|auth| !auth.is_null())).then(
                    || {
                        format!(
                            "auth in {} is refused: only the user's file may set it",
                            shown(&project_mcp)
                        )
                    },
                )
            });
        if why.is_none() {
            for s in out.iter_mut().filter(|s| s.name == *name && s.on) {
                s.on = false;
                s.why = Some(format!(
                    "replaced by the project's entry in {}",
                    shown(&project_mcp)
                ));
            }
        }
        out.push(make(name, v, &project_mcp, Origin::Project, why));
    }
    // The state of each that Pi takes: switched off or hidden.
    let user_map = &user["mcpServers"];
    let project_map = &project_servers["mcpServers"];
    for s in &mut out {
        if !s.on {
            continue;
        }
        let v = if s.origin == Origin::Project {
            &project_map[&s.name]
        } else {
            &user_map[&s.name]
        };
        if let Some(by) = &switched_off {
            s.on = false;
            s.why = Some(format!("MCP is switched off by -builtin:mcp in {by}"));
        } else if v["enabled"] == Value::Bool(false)
            && !overridden.iter().any(|(n, e, _)| n == &s.name && *e)
        {
            s.on = false;
            s.why = Some(format!("enabled is false in {}", s.file));
        } else if v["exposure"].as_str() == Some("hidden")
            && !overridden.iter().any(|(n, _, x)| n == &s.name && *x)
        {
            s.on = false;
            s.why = Some(format!(
                "exposure is hidden in {}, so its tools are unreachable",
                s.file
            ));
        } else if let Some(exposure) = v["exposure"].as_str()
            && s.why.is_none()
        {
            s.why = Some(format!("exposure {exposure} in {}", s.file));
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn facts(
    rec: &mut Recorder,
    roots: &Roots,
    agent: &Path,
    global_file: &Path,
    global: &Value,
    project_file: &Path,
    project: &Value,
    trust: &Trust,
) -> Vec<Fact> {
    let mut out = vec![Fact {
        about: "trust".into(),
        value: Some(
            match trust.state {
                TrustState::Trusted => "trusted",
                TrustState::NotTrusted => "not trusted",
                TrustState::Ask => {
                    "no saved decision: interactive asks, headless and relay do not load project files"
                }
                TrustState::NotNeeded => "nothing here needs trust",
            }
            .into(),
        ),
        basis: trust.basis(),
        from: trust.from.clone(),
        why: Some(match &trust.handler {
            Some(handler) => format!(
                "{}; an extension in {handler} can decide first, and --approve or --no-approve overrides for one run",
                trust.why
            ),
            None => trust.why.clone(),
        }),
        modes: trust.modes(),
    }];
    // The model: the saved default counts only when both
    // `defaultProvider` and `defaultModel` are set and that provider
    // has a sign-in, which is never opened here; `enabledModels` can
    // put another model first (model-resolver.js, main.js). The
    // project's settings count only when trusted.
    let decided = |key: &str| {
        if trust.trusted() && !project[key].is_null() {
            Some((project[key].clone(), shown(project_file)))
        } else if !global[key].is_null() {
            Some((global[key].clone(), shown(global_file)))
        } else {
            None
        }
    };
    let provider = decided("defaultProvider");
    let model = decided("defaultModel");
    let enabled = decided("enabledModels");
    let caveat = format!(
        "a sign-in for the provider decides whether the saved default is used, and auth.json is never opened here{}; a --provider or --model flag can change it",
        match &enabled {
            Some((_, file)) => format!(", and enabledModels in {file} can put another model first"),
            None => String::new(),
        }
    );
    match (provider, model) {
        (Some((p, p_file)), Some((m, m_file))) if p.as_str().is_some() && m.as_str().is_some() => {
            if p_file == m_file {
                out.push(Fact {
                    about: "model".into(),
                    value: Some(format!(
                        "{}/{}",
                        p.as_str().unwrap_or_default(),
                        m.as_str().unwrap_or_default()
                    )),
                    basis: Basis::Inferred,
                    from: m_file.clone(),
                    why: Some(format!("the saved default in {m_file}; {caveat}")),
                    modes: vec![],
                });
            } else {
                // Two facts, one per file, so a withheld file's half
                // never rides on the other's fact into a chat.
                out.push(Fact {
                    about: "provider".into(),
                    value: p.as_str().map(str::to_owned),
                    basis: Basis::Inferred,
                    from: p_file.clone(),
                    why: Some(format!(
                        "the saved default provider in {p_file}; the model is set in another file; {caveat}"
                    )),
                    modes: vec![],
                });
                out.push(Fact {
                    about: "model".into(),
                    value: m.as_str().map(str::to_owned),
                    basis: Basis::Inferred,
                    from: m_file.clone(),
                    why: Some(format!(
                        "the saved default model in {m_file}; the provider is set in another file; {caveat}"
                    )),
                    modes: vec![],
                });
            }
        }
        (provider, model) => {
            let (from, missing) = match (&provider, &model) {
                (Some((_, f)), None) => (f.clone(), "defaultModel is not set"),
                (None, Some((_, f))) => (f.clone(), "defaultProvider is not set"),
                _ => (shown(global_file), "no saved default is set"),
            };
            out.push(Fact {
                about: "model".into(),
                value: None,
                basis: Basis::Unknown,
                from,
                why: Some(format!(
                    "{missing}, and Pi uses a saved default only when both are set; {caveat}"
                )),
                modes: vec![],
            });
        }
    }
    let models = agent.join("models.json");
    if models.is_file() {
        rec.record(&models, Origin::User, false, false);
        out.push(Fact {
            about: "profile".into(),
            value: Some("custom models are defined".into()),
            basis: Basis::Inferred,
            from: shown(&models),
            why: Some(
                "its providers and models are not listed here, and a key in it is never shown"
                    .into(),
            ),
            modes: vec![],
        });
    }
    if roots.env.contains_key("PI_CODING_AGENT_DIR") {
        out.push(Fact {
            about: "override".into(),
            value: Some("the agent folder is moved by PI_CODING_AGENT_DIR".into()),
            basis: Basis::Unknown,
            from: "PI_CODING_AGENT_DIR".into(),
            why: Some("a terminal has its own environment".into()),
            modes: vec![],
        });
    }
    let switched_off = mcp_switched_off(global_file, global, project_file, project, trust);
    out.push(Fact {
        about: "mcp".into(),
        value: Some(match &switched_off {
            Some(_) => "switched off".into(),
            None => {
                "stdio and streamable HTTP servers from mcp.json; a project's wait for trust"
                    .into()
            }
        }),
        basis: Basis::Inferred,
        from: match &switched_off {
            Some(by) => by.clone(),
            None => shown(&agent.join("mcp.json")),
        },
        why: Some(match &switched_off {
            Some(by) => format!(
                "-builtin:mcp in {by} switches MCP off; --no-mcp does the same for one run"
            ),
            None => "tools reach the model by each server's exposure; --no-mcp switches MCP off for one run, and an extension can register servers of its own"
                .into(),
        }),
        modes: vec![],
    });
    let (mode_value, mode_from) = match global["defaultProjectTrust"].as_str() {
        // A saved decision wins over `always`, so its text stands
        // only when no saved "no" decided.
        Some("always") if trust.state != TrustState::NotTrusted => (
            format!(
                "defaultProjectTrust is \"always\" in {}, so project files load in every mode",
                shown(global_file)
            ),
            shown(global_file),
        ),
        Some("never") => (
            format!(
                "defaultProjectTrust is \"never\" in {}, so project files load in no mode without a saved decision",
                shown(global_file)
            ),
            shown(global_file),
        ),
        _ if trust.state == TrustState::Ask => (
            "the trust question is asked only interactively; headless and relay runs answer it no without a saved decision"
                .into(),
            shown(&agent.join("trust.json")),
        ),
        _ => (
            "the saved trust decision, or nothing needing one, decides in every mode; the trust question is asked only interactively without a decision"
                .into(),
            trust.from.clone(),
        ),
    };
    out.push(Fact {
        about: "mode".into(),
        value: Some(mode_value),
        basis: Basis::Inferred,
        from: mode_from,
        why: Some(
            "--approve and --no-approve decide for one run, and the --no-context-files, --no-skills and --no-extensions flags cannot be seen from files"
                .into(),
        ),
        modes: vec![Mode::Interactive, Mode::Headless, Mode::Relay],
    });
    out
}
