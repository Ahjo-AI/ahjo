//! What Pi reads, from its source at 0.73.1
//! (`@mariozechner/pi-coding-agent/dist`: `config.js`,
//! `core/resource-loader.js`, `core/skills.js`,
//! `core/settings-manager.js`, `core/package-manager.js`,
//! `core/extensions/types.d.ts`). No run was signed in, so every state
//! here is inferred from that source unless it says it cannot be known.
//! `auth.json` in the agent folder is credentials and is never opened.
//!
//! Pi has no folder trust in that source: project files load as
//! written, including project extensions, which are code Pi runs. Its
//! off switches are flags (`--no-context-files`, `--no-skills`,
//! `--no-extensions`, `--no-prompt-templates`), which a reader of files
//! cannot see, and the `!`/`+`/`-` patterns in settings, which it can.
//!
//! Instructions: `SYSTEM.md` replaces the system prompt and
//! `APPEND_SYSTEM.md` is added to it, each from `<folder>/.pi/` else the
//! agent folder (`$PI_CODING_AGENT_DIR`, else `~/.pi/agent`). Then the
//! context files: the agent folder's first, then every ancestor from
//! the filesystem root down to the folder — no stop at a repository —
//! one per folder, the first of `AGENTS.md`, `AGENTS.MD`, `CLAUDE.md`,
//! `CLAUDE.MD` that is there.
//!
//! Settings: the agent folder's `settings.json`, then
//! `<folder>/.pi/settings.json` over it, nested objects merged one
//! level deep. Resources resolve in this order: packages (the
//! project's, then the user's), the settings' own `extensions`,
//! `skills` and `prompts` entries (the project's, then the user's),
//! then what is found on disk: the project's `.pi` folders and
//! `.agents/skills` from the folder up to the repository root, then the
//! user's. A skill with no description does not load; one with
//! `disable-model-invocation` is left out of the prompt and runs only
//! when asked for by name.
//!
//! Extensions are Pi's hooks: code that registers handlers for events
//! (`session_start`, `tool_call`, …) and tools and commands of its own.
//! Which events one handles is read from its text here, never by
//! running it, so a handler registered conditionally or from another
//! file is missed; that limit is said on each hook. An extension can
//! also add resources of its own at `resources_discover`, which no
//! file here can show. Pi has no MCP client in this source: no server
//! is configured in its files, and tools beyond the built-ins come
//! from extensions.

use super::{
    Roots, ancestors, front_matter, git_root, glob, instruction, json_file, shown, source, target,
};
use ahjo_harness_contract::shape::{
    Basis, Fact, Hook, HookAt, Instruction, Load, Mode, Origin, SeenSkill, Setting, Shape,
};
use serde_json::Value;
use std::path::{Path, PathBuf};

const SRC: &str = "pi 0.73.1 source";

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

pub fn read(roots: &Roots, dir: &Path) -> Shape {
    let mut shape = Shape::default();
    let agent = agent_dir(roots);
    let root = git_root(dir);
    shape.root = root.as_ref().map(|r| shown(r));
    let global_file = agent.join("settings.json");
    let project_file = dir.join(".pi/settings.json");
    shape.files = vec![
        source(&global_file, Origin::User, false),
        source(&project_file, Origin::Project, false),
    ];
    let global = json_file(&global_file, &mut shape.notes).unwrap_or(Value::Null);
    let project = json_file(&project_file, &mut shape.notes).unwrap_or(Value::Null);

    shape.instructions = instructions(roots, &agent, dir, root.as_deref());
    let resources = resources(
        roots,
        &agent,
        dir,
        root.as_deref(),
        &global,
        &project,
        &mut shape.notes,
    );
    shape.skills = skills(&resources.skills);
    shape.hooks = hooks(&resources.extensions);
    shape.settings = settings(&global_file, &global, &project_file, &project);
    // No servers: Pi has no MCP client in this source (see the module
    // note); the fact below says so where a reader looks for them.
    shape.facts = facts(
        roots,
        &agent,
        &global_file,
        &global,
        &project_file,
        &project,
    );
    if !resources.prompts.is_empty() {
        shape.notes.push(format!(
            "{} prompt template(s) load as slash commands; they are not instructions or skills",
            resources.prompts.len()
        ));
    }
    shape.notes.push(
        "An extension can add skills, prompts and themes of its own when a session starts; those are in no file here"
            .into(),
    );
    shape
}

fn instructions(roots: &Roots, agent: &Path, dir: &Path, root: Option<&Path>) -> Vec<Instruction> {
    let mut out: Vec<Instruction> = vec![];
    // The system prompt files: the project's wins over the agent
    // folder's, for each of the two (resource-loader.js).
    for (name, what) in [
        ("SYSTEM.md", "replaces the system prompt"),
        ("APPEND_SYSTEM.md", "is added to the system prompt"),
    ] {
        let project = instruction(&dir.join(".pi").join(name), Origin::Project, Load::Start);
        let global = instruction(&agent.join(name), Origin::User, Load::Start);
        if let Some(mut i) = project {
            i.basis = Some(Basis::Inferred);
            i.why = Some(format!("{what}; {SRC}"));
            out.push(i);
            if let Some(mut g) = global {
                g.load = Load::Off;
                g.basis = Some(Basis::Inferred);
                g.why = Some(format!("the project's {name} is read instead; {SRC}"));
                out.push(g);
            }
        } else if let Some(mut g) = global {
            g.basis = Some(Basis::Inferred);
            g.why = Some(format!("{what}; {SRC}"));
            out.push(g);
        }
    }
    // Context files: the agent folder's, then root down to the folder,
    // one per folder (resource-loader.js `loadProjectContextFiles`).
    let candidates = ["AGENTS.md", "AGENTS.MD", "CLAUDE.md", "CLAUDE.MD"];
    let mut seen: Vec<String> = vec![];
    let mut folder = |d: &Path, origin: Origin, out: &mut Vec<Instruction>| {
        let mut winner: Option<String> = None;
        for name in candidates {
            let path = d.join(name);
            let Some(mut i) = instruction(&path, origin, Load::Start) else {
                continue;
            };
            if seen.contains(&i.path) {
                continue;
            }
            seen.push(i.path.clone());
            i.basis = Some(Basis::Inferred);
            match &winner {
                None => {
                    winner = Some(name.to_owned());
                    i.why = Some(SRC.into());
                }
                Some(first) => {
                    i.load = Load::Off;
                    i.why = Some(format!("{first} in this folder is read instead; {SRC}"));
                }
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
    let _ = roots;
    out
}

/// One resource file Pi would load, where it came from, and whether a
/// settings pattern switches it off.
struct Resource {
    path: PathBuf,
    origin: Origin,
    on: bool,
}

struct Resources {
    skills: Vec<Resource>,
    extensions: Vec<Resource>,
    prompts: Vec<Resource>,
}

/// Whether a settings pattern list leaves `path` on: `!pattern`
/// excludes, `+pattern` forces in, `-pattern` forces out, in that
/// order (package-manager.js `isEnabledByOverrides`).
fn enabled_by(patterns: &[String], path: &Path, base: &Path) -> bool {
    let rel = path.strip_prefix(base).unwrap_or(path);
    let rel = shown(rel);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let matches =
        |pattern: &str| glob(pattern, &rel) || glob(pattern, &name) || glob(pattern, &shown(path));
    let mut on = true;
    if patterns
        .iter()
        .filter_map(|p| p.strip_prefix('!'))
        .any(matches)
    {
        on = false;
    }
    if patterns
        .iter()
        .filter_map(|p| p.strip_prefix('+'))
        .any(matches)
    {
        on = true;
    }
    if patterns
        .iter()
        .filter_map(|p| p.strip_prefix('-'))
        .any(matches)
    {
        on = false;
    }
    on
}

/// The plain entries of a settings list: those that name a path, not a
/// pattern (package-manager.js `splitPatterns`).
fn plain(entries: &[String]) -> Vec<&String> {
    entries
        .iter()
        .filter(|e| !e.starts_with(['!', '+', '-']))
        .collect()
}

/// Skill files under a folder: a folder holding `SKILL.md` is a skill
/// and is not searched further; `.md` files directly in the top folder
/// are skills too when `root_files` (skills.js, package-manager.js).
/// Ignore files (`.gitignore`, `.ignore`, `.fdignore`) in the folder
/// leave files out; only their plain shapes are read here.
fn skill_files(folder: &Path, root_files: bool, depth: usize) -> Vec<PathBuf> {
    let mut out = vec![];
    let Ok(entries) = std::fs::read_dir(folder) else {
        return out;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    if folder.join("SKILL.md").is_file() {
        return vec![folder.join("SKILL.md")];
    }
    for path in entries {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with('.') || name == "node_modules" {
            continue;
        }
        if path.is_dir() && depth < 8 {
            out.extend(skill_files(&path, false, depth + 1));
        } else if root_files && path.is_file() && name.ends_with(".md") {
            out.push(path);
        }
    }
    out
}

/// Extension entries in a folder: its `package.json` `pi.extensions`,
/// else its `index.ts`/`index.js`, else each `.ts`/`.js` file and each
/// subfolder's entries (package-manager.js).
fn extension_files(folder: &Path) -> Vec<PathBuf> {
    if let Some(entries) = manifest_entries(folder, "extensions") {
        return entries;
    }
    for name in ["index.ts", "index.js"] {
        if folder.join(name).is_file() {
            return vec![folder.join(name)];
        }
    }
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
        if path.is_file() && (name.ends_with(".ts") || name.ends_with(".js")) {
            out.push(path);
        } else if path.is_dir() {
            if let Some(found) = manifest_entries(&path, "extensions") {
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

/// What a folder's `package.json` `pi.<kind>` names, when it names any
/// that are there.
fn manifest_entries(folder: &Path, kind: &str) -> Option<Vec<PathBuf>> {
    let text = std::fs::read_to_string(folder.join("package.json")).ok()?;
    let pkg: Value = serde_json::from_str(&text).ok()?;
    let named = strings(&pkg["pi"][kind]);
    let found: Vec<PathBuf> = named
        .iter()
        .map(|p| folder.join(p))
        .filter(|p| p.exists())
        .collect();
    (!found.is_empty()).then_some(found)
}

/// The resources of one package folder: its manifest's entries, else
/// its `extensions`, `skills` and `prompts` folders.
fn package_resources(folder: &Path, origin: Origin, out: &mut Resources) {
    let add = |paths: Vec<PathBuf>, list: &mut Vec<Resource>| {
        for path in paths {
            list.push(Resource {
                path,
                origin,
                on: true,
            });
        }
    };
    match manifest_entries(folder, "extensions") {
        Some(entries) => {
            let mut files = vec![];
            for e in entries {
                if e.is_dir() {
                    files.extend(extension_files(&e));
                } else {
                    files.push(e);
                }
            }
            add(files, &mut out.extensions);
        }
        None => add(
            extension_files(&folder.join("extensions")),
            &mut out.extensions,
        ),
    }
    match manifest_entries(folder, "skills") {
        Some(entries) => {
            let mut files = vec![];
            for e in entries {
                if e.is_dir() {
                    files.extend(skill_files(&e, true, 0));
                } else {
                    files.push(e);
                }
            }
            add(files, &mut out.skills);
        }
        None => add(
            skill_files(&folder.join("skills"), true, 0),
            &mut out.skills,
        ),
    }
    match manifest_entries(folder, "prompts") {
        Some(entries) => add(entries, &mut out.prompts),
        None => add(md_files(&folder.join("prompts")), &mut out.prompts),
    }
}

fn md_files(folder: &Path) -> Vec<PathBuf> {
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
        })
        .collect();
    out.sort();
    out
}

/// Where an installed package is: a local path as written, an `npm:`
/// or `git:` source under the agent or project folder when it is
/// already installed there. Nothing is fetched.
fn package_folder(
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
    if let Some(name) = source.strip_prefix("npm:") {
        let name = name.rsplit('@').next().unwrap_or(name);
        let path = base.join("npm/node_modules").join(name);
        return path.is_dir().then_some(path);
    }
    if source.starts_with("git:") || source.contains("://") {
        // The clone's folder name is Pi's to choose; a package that is
        // not a plain path is not guessed at here.
        return None;
    }
    let path = expand(roots, source);
    let path = if path.is_absolute() {
        path
    } else {
        base.join(&path)
    };
    path.is_dir().then_some(path)
}

fn resources(
    roots: &Roots,
    agent: &Path,
    dir: &Path,
    root: Option<&Path>,
    global: &Value,
    project: &Value,
    notes: &mut Vec<String>,
) -> Resources {
    let mut out = Resources {
        skills: vec![],
        extensions: vec![],
        prompts: vec![],
    };
    // Packages first, the project's before the user's
    // (package-manager.js `resolve`).
    for (settings, origin, is_project) in [
        (project, Origin::Project, true),
        (global, Origin::User, false),
    ] {
        for entry in settings["packages"].as_array().into_iter().flatten() {
            let source = entry
                .as_str()
                .or_else(|| entry["source"].as_str())
                .unwrap_or_default();
            match package_folder(roots, agent, dir, source, is_project) {
                Some(folder) => package_resources(&folder, origin, &mut out),
                None => notes.push(
                    "A package named in settings is not installed where Pi would put it, or is a git source; its resources are not shown"
                        .into(),
                ),
            }
        }
    }
    // The settings' own entries, the project's before the user's.
    for (settings, origin, base) in [
        (project, Origin::Project, dir.join(".pi")),
        (global, Origin::User, agent.to_owned()),
    ] {
        for (kind, list) in [
            ("extensions", &mut out.extensions),
            ("skills", &mut out.skills),
            ("prompts", &mut out.prompts),
        ] {
            let entries = strings(&settings[kind]);
            for written in plain(&entries) {
                let path = expand(roots, written);
                let path = if path.is_absolute() {
                    path
                } else {
                    base.join(&path)
                };
                let found: Vec<PathBuf> = if path.is_dir() {
                    match kind {
                        "extensions" => extension_files(&path),
                        "skills" => skill_files(&path, true, 0),
                        _ => md_files(&path),
                    }
                } else if path.is_file() {
                    vec![path]
                } else {
                    vec![]
                };
                for path in found {
                    list.push(Resource {
                        on: enabled_by(&entries, &path, &base),
                        path,
                        origin,
                    });
                }
            }
        }
    }
    // What is found on disk: the project's, then the user's, each
    // switched by its own settings' patterns.
    let project_base = dir.join(".pi");
    let project_patterns = |kind: &str| strings(&project[kind]);
    let global_patterns = |kind: &str| strings(&global[kind]);
    let auto = |paths: Vec<PathBuf>,
                origin: Origin,
                patterns: &[String],
                base: &Path,
                list: &mut Vec<Resource>| {
        for path in paths {
            list.push(Resource {
                on: enabled_by(patterns, &path, base),
                path,
                origin,
            });
        }
    };
    auto(
        extension_files(&project_base.join("extensions")),
        Origin::Project,
        &project_patterns("extensions"),
        &project_base,
        &mut out.extensions,
    );
    let mut project_skills = skill_files(&project_base.join("skills"), true, 0);
    // `.agents/skills` from the folder up to the repository root, or to
    // the filesystem root outside one (package-manager.js).
    let mut d = dir.to_owned();
    loop {
        let folder = d.join(".agents/skills");
        if folder != roots.home.dir.join(".agents/skills") {
            project_skills.extend(skill_files(&folder, false, 0));
        }
        if Some(d.as_path()) == root || d.parent().is_none() {
            break;
        }
        d = d.parent().map(Path::to_owned).unwrap_or_default();
    }
    auto(
        project_skills,
        Origin::Project,
        &project_patterns("skills"),
        &project_base,
        &mut out.skills,
    );
    auto(
        md_files(&project_base.join("prompts")),
        Origin::Project,
        &project_patterns("prompts"),
        &project_base,
        &mut out.prompts,
    );
    auto(
        extension_files(&agent.join("extensions")),
        Origin::User,
        &global_patterns("extensions"),
        agent,
        &mut out.extensions,
    );
    let mut user_skills = skill_files(&agent.join("skills"), true, 0);
    user_skills.extend(skill_files(
        &roots.home.dir.join(".agents/skills"),
        false,
        0,
    ));
    auto(
        user_skills,
        Origin::User,
        &global_patterns("skills"),
        agent,
        &mut out.skills,
    );
    auto(
        md_files(&agent.join("prompts")),
        Origin::User,
        &global_patterns("prompts"),
        agent,
        &mut out.prompts,
    );
    out
}

fn skills(resources: &[Resource]) -> Vec<SeenSkill> {
    let mut out: Vec<SeenSkill> = vec![];
    for r in resources {
        let Ok(text) = std::fs::read_to_string(&r.path) else {
            continue;
        };
        let front = front_matter(&text);
        let folder = r
            .path
            .parent()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let name = front
            .get("name")
            .filter(|n| !n.is_empty())
            .cloned()
            .unwrap_or(folder);
        let description = front.get("description").cloned().unwrap_or_default();
        let mut s = SeenSkill {
            name,
            description: description.clone(),
            path: shown(&r.path),
            target: r.path.parent().and_then(target).map(|p| shown(&p)),
            origin: r.origin,
            load: Load::Start,
            why: None,
            basis: Some(Basis::Inferred),
            modes: vec![],
        };
        if !r.on {
            s.load = Load::Off;
            s.why = Some(format!("switched off by a settings pattern; {SRC}"));
        } else if description.trim().is_empty() {
            // A skill with no description does not load (skills.js).
            s.load = Load::Off;
            s.why = Some(format!(
                "it has no description, so Pi does not load it; {SRC}"
            ));
        } else if front.get("disable-model-invocation").map(String::as_str) == Some("true") {
            s.why = Some(format!(
                "left out of the prompt; only when asked for by name; {SRC}"
            ));
        } else {
            s.why = Some(SRC.into());
        }
        out.push(s);
    }
    // The first skill of a name wins; the same file twice is one skill
    // (skills.js `loadSkills`).
    let mut seen_names: Vec<(String, String)> = vec![];
    let mut seen_paths: Vec<String> = vec![];
    out.retain(|s| {
        let real = Path::new(&s.path)
            .canonicalize()
            .map(|p| shown(&p))
            .unwrap_or_else(|_| s.path.clone());
        if seen_paths.contains(&real) {
            false
        } else {
            seen_paths.push(real);
            true
        }
    });
    for s in &mut out {
        if s.load == Load::Off {
            continue;
        }
        if let Some((_, first)) = seen_names.iter().find(|(n, _)| *n == s.name) {
            s.load = Load::Off;
            s.why = Some(format!("shadowed by {first}; {SRC}"));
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
        let text = std::fs::read_to_string(&r.path).unwrap_or_default();
        let events = extension_events(&text);
        let registers = [("registerTool", "a tool"), ("registerCommand", "a command")]
            .iter()
            .filter(|(word, _)| text.contains(word))
            .map(|(_, what)| *what)
            .collect::<Vec<_>>()
            .join(" and ");
        let note = if events.is_empty() {
            format!(
                "an extension; no event handler is named in its text{}; {SRC}",
                if registers.is_empty() {
                    String::new()
                } else {
                    format!(", and it registers {registers}")
                }
            )
        } else {
            format!(
                "an extension handler named in its text; one registered conditionally or from another file is missed{}; {SRC}",
                if registers.is_empty() {
                    String::new()
                } else {
                    format!("; it also registers {registers}")
                }
            )
        };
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
                note: Some(if r.on {
                    note.clone()
                } else {
                    format!("switched off by a settings pattern; {note}")
                }),
                at: HookAt {
                    event,
                    group: 0,
                    index: i,
                    ..HookAt::default()
                },
                basis: Some(Basis::Inferred),
                modes: vec![],
            });
        }
    }
    out
}

/// Every setting each file makes. Objects are opened one level; the
/// project's value wins, and a nested object merges, so only the keys
/// it sets again are overridden.
fn settings(
    global_file: &Path,
    global: &Value,
    project_file: &Path,
    project: &Value,
) -> Vec<Setting> {
    let mut out: Vec<Setting> = vec![];
    for (file, origin, value) in [
        (global_file, Origin::User, global),
        (project_file, Origin::Project, project),
    ] {
        let Some(map) = value.as_object() else {
            continue;
        };
        for (key, v) in map {
            match v.as_object() {
                Some(inner) if !inner.is_empty() => {
                    for (k, x) in inner {
                        out.push(setting(file, origin, &format!("{key}.{k}"), x));
                    }
                }
                _ => out.push(setting(file, origin, key, v)),
            }
        }
    }
    let n = out.len();
    for i in 0..n {
        out[i].overridden = out[i + 1..].iter().any(|s| s.key == out[i].key);
    }
    out
}

fn setting(file: &Path, origin: Origin, key: &str, value: &Value) -> Setting {
    Setting {
        key: key.to_owned(),
        value: value.clone(),
        file: shown(file),
        origin,
        overridden: false,
        why: Some(SRC.into()),
        basis: Some(Basis::Inferred),
        modes: vec![],
    }
}

fn facts(
    roots: &Roots,
    agent: &Path,
    global_file: &Path,
    global: &Value,
    project_file: &Path,
    project: &Value,
) -> Vec<Fact> {
    let mut out = vec![Fact {
        about: "trust".into(),
        value: Some("no folder trust: project files, extensions included, load as written".into()),
        basis: Basis::Inferred,
        from: "core/resource-loader.js".into(),
        why: Some(format!("no trust gate is in the {SRC}")),
        modes: vec![],
    }];
    // The model: the project's settings over the user's, as Pi merges
    // them; a flag can still change it.
    let decided = |key: &str| {
        if !project[key].is_null() {
            Some((project[key].clone(), shown(project_file)))
        } else if !global[key].is_null() {
            Some((global[key].clone(), shown(global_file)))
        } else {
            None
        }
    };
    match (decided("defaultProvider"), decided("defaultModel")) {
        (provider, Some((model, from))) => out.push(Fact {
            about: "model".into(),
            value: Some(match provider {
                Some((p, _)) if p.as_str().is_some() && model.as_str().is_some() => {
                    format!("{}/{}", p.as_str().unwrap_or_default(), model.as_str().unwrap_or_default())
                }
                _ => model.as_str().unwrap_or_default().to_owned(),
            }),
            basis: Basis::Inferred,
            from,
            why: Some(format!(
                "the default model in settings; a --provider or --model flag can change it; {SRC}"
            )),
            modes: vec![],
        }),
        _ => out.push(Fact {
            about: "model".into(),
            value: None,
            basis: Basis::Unknown,
            from: shown(global_file),
            why: Some(format!(
                "no default model is set, and which model a session picks is not in these files; {SRC}"
            )),
            modes: vec![],
        }),
    }
    if agent.join("models.json").is_file() {
        out.push(Fact {
            about: "profile".into(),
            value: Some("custom models are defined".into()),
            basis: Basis::Inferred,
            from: shown(&agent.join("models.json")),
            why: Some(format!(
                "its providers and models are not listed here, and a key in it is never shown; {SRC}"
            )),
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
    out.push(Fact {
        about: "mcp".into(),
        value: Some("no MCP client: tools beyond the built-ins come from extensions".into()),
        basis: Basis::Inferred,
        from: "core/extensions/types.d.ts".into(),
        why: Some(format!("no MCP configuration is read in the {SRC}")),
        modes: vec![],
    });
    out.push(Fact {
        about: "mode".into(),
        value: None,
        basis: Basis::Unknown,
        from: "core/resource-loader.js".into(),
        why: Some(format!(
            "interactive, headless and relay (RPC) load the same files in the {SRC}, but no run showed it, and the --no-context-files, --no-skills and --no-extensions flags cannot be seen from files"
        )),
        modes: vec![Mode::Interactive, Mode::Headless, Mode::Relay],
    });
    out
}
