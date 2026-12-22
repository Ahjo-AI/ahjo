//! What Grok Build reads, from its bundled user guide (`docs/user-guide`:
//! 05-configuration, 07-mcp-servers, 08-skills, 10-hooks, 12-project-rules,
//! 26-config-reference) and checked with `grok inspect --json` from Grok
//! 1.0.116 in scratch folders, signed out. Each thing says which of the
//! two its state rests on.
//!
//! Folder trust gates the project together: its instructions, skills,
//! hooks and repo-local MCP servers load only in a trusted folder, and
//! the user's own hooks wait for trust in an interactive session but run
//! headless (10-hooks). A grant is `[folders."<path>"] trusted = true` in
//! `$GROK_HOME/trusted_folders.toml` (observed: `--trust` writes it) and
//! covers subdirectories of the same repository, not a nested checkout.
//! `GROK_FOLDER_TRUST=0` or `[folder_trust] enabled = false` ungates all
//! of it, unless a requirements file locks it on.
//!
//! Instructions: the home sources first (`$GROK_HOME`, then `~/.claude`
//! and `~/.cursor` while their compatibility cells are on, then
//! `[paths] extra_rule_dirs`), each its named files then `rules/*.md`;
//! then every folder from the repository root down to the folder (only
//! the folder outside a repository), its named files, `.claude/CLAUDE*.md`
//! and rules directories. Files `.gitignore` leaves out are skipped, and
//! a project file linked outside the repository is not loaded at start
//! (12-project-rules; the gitignore skip and the untrusted and non-repo
//! cases were seen in `inspect`).
//!
//! Configuration layers, lowest first: `managed_config.toml` (`/etc/grok`,
//! then `$GROK_HOME`), `$GROK_HOME/config.toml`, each `.grok/config.toml`
//! from the root down (only its `[mcp_servers]`, `[plugins]`, `[env]`,
//! `[permission]` and `[mcp]` load), then `requirements.toml`
//! (`$GROK_HOME`, then `/etc/grok`), which clamps the rest
//! (05-configuration). Remote settings, MDM and experiments can change
//! all of this and are in no file here, so they are named in a note.
//! Plugins' skills, hooks and servers are not shown either.

use super::{
    Roots, ancestors, below, front_matter, git_root, glob, instruction, json_file, shown, source,
    target, toml_file,
};
use ahjo_harness_contract::shape::{
    Basis, Fact, Hook, HookAt, Instruction, Load, Mode, Origin, SeenSkill, Server, Setting, Shape,
    Source,
};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The named instruction files, in the order Grok checks them in a folder
/// (12-project-rules; `CLAUDE.md` before `AGENTS.md` seen in `inspect`).
const NAMED: &[&str] = &[
    "Agents.md",
    "Claude.md",
    "CLAUDE.md",
    "CLAUDE.local.md",
    "AGENT.md",
    "AGENTS.md",
];

const SEEN: &str = "grok inspect 1.0.116";

fn grok_home(roots: &Roots) -> PathBuf {
    match roots.env.get("GROK_HOME") {
        Some(dir) if !dir.is_empty() => expand(roots, dir),
        _ => roots.home.dir.join(".grok"),
    }
}

fn expand(roots: &Roots, written: &str) -> PathBuf {
    match written.strip_prefix("~/") {
        Some(rest) => roots.home.dir.join(rest),
        None if written == "~" => roots.home.dir.clone(),
        None => PathBuf::from(written),
    }
}

/// A configuration layer: its file, its value, and whether it is a
/// project's (which loads only some sections, some only when trusted).
struct Layer {
    file: Source,
    value: Value,
    project: bool,
}

/// The value of `key` that wins among the layers that load it, and the
/// file that sets it. A project's layer loads no general setting.
fn decided(layers: &[Layer], key: &[&str]) -> Option<(Value, String)> {
    layers.iter().rev().filter(|l| !l.project).find_map(|l| {
        let v = key.iter().fold(&l.value, |v, k| &v[*k]);
        (!v.is_null()).then(|| (v.clone(), l.file.path.clone()))
    })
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

/// Whether a compatibility cell is on: its variable, then the user's
/// `[compat.<vendor>]`, then on (05-configuration).
fn compat(roots: &Roots, layers: &[Layer], vendor: &str, surface: &str) -> bool {
    let var = format!(
        "GROK_{}_{}_ENABLED",
        vendor.to_uppercase(),
        surface.to_uppercase()
    );
    if let Some(v) = roots.env.get(&var) {
        return !matches!(v.as_str(), "0" | "false" | "no" | "off");
    }
    decided(layers, &["compat", vendor, surface])
        .and_then(|(v, _)| v.as_bool())
        .unwrap_or(true)
}

/// How the folder stands with folder trust, and what decided it.
struct Trust {
    trusted: bool,
    /// Folder trust itself is switched off, so nothing is gated.
    ungated: bool,
    from: String,
    why: String,
}

fn trust(roots: &Roots, home: &Path, dir: &Path, root: Option<&Path>, layers: &[Layer]) -> Trust {
    let store = home.join("trusted_folders.toml");
    let locked = layers
        .iter()
        .filter(|l| l.file.path.ends_with("requirements.toml"))
        .any(|l| l.value["folder_trust"]["enabled"] == Value::Bool(true));
    let off = roots
        .env
        .get("GROK_FOLDER_TRUST")
        .is_some_and(|v| matches!(v.as_str(), "0" | "false" | "no" | "off"))
        || decided(layers, &["folder_trust", "enabled"])
            .is_some_and(|(v, _)| v == Value::Bool(false));
    if off && !locked {
        return Trust {
            trusted: true,
            ungated: true,
            from: if roots.env.contains_key("GROK_FOLDER_TRUST") {
                "GROK_FOLDER_TRUST".into()
            } else {
                decided(layers, &["folder_trust", "enabled"])
                    .map(|(_, f)| f)
                    .unwrap_or_else(|| shown(&store))
            },
            why: "folder trust is switched off, so nothing waits for it (docs 10-hooks)".into(),
        };
    }
    // Home and the filesystem root count as trusted (docs 10-hooks).
    if dir == roots.home.dir || dir.parent().is_none() {
        return Trust {
            trusted: true,
            ungated: false,
            from: shown(&store),
            why: "the home folder and the filesystem root count as trusted (docs 10-hooks)".into(),
        };
    }
    let mut notes = vec![];
    let grants = toml_file(&store, &mut notes);
    let mut decided_grant: Option<bool> = None;
    if let Some(folders) = grants.as_ref().and_then(|g| g["folders"].as_object()) {
        // The nearest grant that covers the folder: an ancestor grant
        // covers its repository's subdirectories, not a nested checkout.
        let mut best: Option<(usize, bool)> = None;
        for (path, grant) in folders {
            let at = Path::new(path);
            let covers = dir.starts_with(at)
                && (at == dir || git_root(at).as_deref() == root || root.is_none());
            if covers && let Some(t) = grant["trusted"].as_bool() {
                let depth = at.components().count();
                if best.is_none_or(|(d, _)| depth >= d) {
                    best = Some((depth, t));
                }
            }
        }
        decided_grant = best.map(|(_, t)| t);
    }
    Trust {
        trusted: decided_grant == Some(true),
        ungated: false,
        from: shown(&store),
        why: match decided_grant {
            Some(true) => format!("a grant in the folder-trust store covers it; {SEEN}"),
            Some(false) => {
                "the folder-trust store records it as not trusted (docs 10-hooks)".into()
            }
            None => format!(
                "no grant covers it, and an untrusted folder's project files do not load; {SEEN}"
            ),
        },
    }
}

pub fn read(roots: &Roots, dir: &Path) -> Shape {
    let mut shape = Shape::default();
    let home = grok_home(roots);
    let root = git_root(dir);
    shape.root = root.as_ref().map(|r| shown(r));
    // The folders Grok reads project files from: root down to the folder,
    // or the folder alone outside a repository.
    let project_dirs: Vec<PathBuf> = match &root {
        Some(r) => ancestors(dir)
            .into_iter()
            .filter(|d| d.starts_with(r))
            .collect(),
        None => vec![dir.to_owned()],
    };

    let mut layers: Vec<Layer> = vec![];
    let etc = roots.etc.join("grok");
    let mut layer_paths: Vec<(PathBuf, Origin, bool)> = vec![
        (etc.join("managed_config.toml"), Origin::Managed, false),
        (home.join("managed_config.toml"), Origin::Managed, false),
        (home.join("config.toml"), Origin::User, false),
    ];
    for d in &project_dirs {
        if d.join(".grok") != home {
            layer_paths.push((d.join(".grok/config.toml"), Origin::Project, true));
        }
    }
    layer_paths.push((home.join("requirements.toml"), Origin::Managed, false));
    layer_paths.push((etc.join("requirements.toml"), Origin::Managed, false));
    for (path, origin, project) in layer_paths {
        if let Some(value) = toml_file(&path, &mut shape.notes) {
            layers.push(Layer {
                file: source(&path, origin, false),
                value,
                project,
            });
        }
    }

    let trust = trust(roots, &home, dir, root.as_deref(), &layers);
    shape.files = vec![
        source(&home.join("config.toml"), Origin::User, true),
        source(&dir.join(".grok/config.toml"), Origin::Project, false),
    ];
    for layer in &layers {
        if layer.file.origin == Origin::Managed
            && !shape.files.iter().any(|f| f.path == layer.file.path)
        {
            shape.files.push(layer.file.clone());
        }
    }

    shape.instructions = instructions(roots, &home, dir, &project_dirs, &trust, &layers);
    shape.skills = skills(roots, &home, dir, &project_dirs, &trust, &layers);
    shape.hooks = hooks(
        roots,
        &home,
        &project_dirs,
        &trust,
        &layers,
        &mut shape.notes,
    );
    shape.settings = settings(&layers, trust.trusted);
    shape.servers = servers(roots, dir, &project_dirs, &trust, &layers, &mut shape.notes);
    shape.facts = facts(roots, &home, &trust, &layers);
    if home.join("disabled-hooks").is_file() {
        shape.notes.push(
            "A disabled-hooks file is present; which hooks it disables cannot be told from it here"
                .into(),
        );
    }
    if decided(&layers, &["plugins", "enabled"]).is_some()
        || decided(&layers, &["plugins", "paths"]).is_some()
        || home.join("installed-plugins").is_dir()
    {
        shape
            .notes
            .push("Plugins may be on: their skills, hooks and servers are not shown".into());
    }
    shape.notes.push(
        "Remote settings, MDM and experiments can change this and are in no file here".into(),
    );
    shape
}

/// The `*.md` files directly in a folder, alphabetical.
fn rule_files(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return vec![];
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "md") && p.is_file())
        .collect();
    out.sort();
    out
}

/// Whether `.gitignore` files from the root down leave `path` out. Only
/// the plain shapes are read: a name, a path from the root, `*` and `**`,
/// a leading `!` to take it back. The last matching line decides.
fn gitignored(root: &Path, dir: &Path, path: &Path) -> bool {
    let mut ignored = false;
    for d in ancestors(dir).into_iter().filter(|d| d.starts_with(root)) {
        let Ok(text) = std::fs::read_to_string(d.join(".gitignore")) else {
            continue;
        };
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let (negated, pattern) = match line.strip_prefix('!') {
                Some(rest) => (true, rest),
                None => (false, line),
            };
            let pattern = pattern.trim_end_matches('/');
            let rel = shown(path.strip_prefix(&d).unwrap_or(path));
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let hit = if pattern.contains('/') {
                let p = pattern.trim_start_matches('/');
                glob(p, &rel) || glob(&format!("**/{p}"), &rel)
            } else {
                glob(pattern, &name)
            };
            if hit {
                ignored = !negated;
            }
        }
    }
    ignored
}

fn push_instruction(out: &mut Vec<Instruction>, i: Option<Instruction>, basis: Basis, why: &str) {
    if let Some(mut i) = i {
        i.basis = Some(basis);
        i.why = Some(match i.why {
            Some(w) => format!("{w}; {why}"),
            None => why.to_owned(),
        });
        // The same file reached twice loads once.
        if !out.iter().any(|o| o.path == i.path) {
            out.push(i);
        }
    }
}

fn instructions(
    roots: &Roots,
    home: &Path,
    dir: &Path,
    project_dirs: &[PathBuf],
    trust: &Trust,
    layers: &[Layer],
) -> Vec<Instruction> {
    let mut out: Vec<Instruction> = vec![];
    // Home sources, in table order (docs 12-project-rules).
    let user_home = &roots.home.dir;
    let mut home_sources: Vec<(PathBuf, Basis, &str)> =
        vec![(home.to_owned(), Basis::Observed, SEEN)];
    if compat(roots, layers, "claude", "agents") || compat(roots, layers, "claude", "rules") {
        home_sources.push((user_home.join(".claude"), Basis::Observed, SEEN));
    }
    if compat(roots, layers, "cursor", "agents") || compat(roots, layers, "cursor", "rules") {
        home_sources.push((
            user_home.join(".cursor"),
            Basis::Inferred,
            "docs 12-project-rules",
        ));
    }
    for (folder, basis, why) in &home_sources {
        let vendor = folder
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .trim_start_matches('.')
            .to_owned();
        let agents_on = *folder == home || compat(roots, layers, &vendor, "agents");
        let rules_on = *folder == home || compat(roots, layers, &vendor, "rules");
        if agents_on {
            for name in NAMED {
                push_instruction(
                    &mut out,
                    instruction(&folder.join(name), Origin::User, Load::Start),
                    *basis,
                    why,
                );
            }
        }
        if rules_on {
            for rule in rule_files(&folder.join("rules")) {
                push_instruction(
                    &mut out,
                    instruction(&rule, Origin::User, Load::Start),
                    *basis,
                    why,
                );
            }
            if vendor == "cursor" {
                for rule in cursor_rules(&folder.join("rules"), Origin::User) {
                    push_instruction(
                        &mut out,
                        Some(rule),
                        Basis::Inferred,
                        "docs 12-project-rules",
                    );
                }
            }
        }
    }
    // `[paths] extra_rule_dirs`: every `*.md` directly inside, whatever
    // the trust (docs 12-project-rules).
    if let Some((dirs, from)) = decided(layers, &["paths", "extra_rule_dirs"]) {
        for written in strings(&dirs) {
            if !written.starts_with('/') && !written.starts_with("~/") {
                continue;
            }
            for rule in rule_files(&expand(roots, &written)) {
                let mut i = instruction(&rule, Origin::User, Load::Start);
                if let Some(i) = &mut i {
                    i.from = Some(from.clone());
                }
                push_instruction(&mut out, i, Basis::Inferred, "docs 12-project-rules");
            }
        }
    }
    // The project, root down to the folder.
    let root = project_dirs
        .first()
        .cloned()
        .unwrap_or_else(|| dir.to_owned());
    for d in project_dirs {
        let mut here: Vec<Instruction> = vec![];
        for name in NAMED {
            if let Some(i) = instruction(&d.join(name), Origin::Project, Load::Start) {
                here.push(i);
            }
        }
        if compat(roots, layers, "claude", "agents") {
            for name in ["CLAUDE.md", "CLAUDE.local.md"] {
                if let Some(i) =
                    instruction(&d.join(".claude").join(name), Origin::Project, Load::Start)
                {
                    here.push(i);
                }
            }
        }
        for (folder, on) in [
            (d.join(".grok/rules"), true),
            (
                d.join(".claude/rules"),
                compat(roots, layers, "claude", "rules"),
            ),
            (
                d.join(".cursor/rules"),
                compat(roots, layers, "cursor", "rules"),
            ),
        ] {
            if on {
                for rule in rule_files(&folder) {
                    if let Some(i) = instruction(&rule, Origin::Project, Load::Start) {
                        here.push(i);
                    }
                }
                if folder.ends_with(".cursor/rules") {
                    here.extend(cursor_rules(&folder, Origin::Project));
                }
            }
        }
        if *d == root
            && compat(roots, layers, "cursor", "rules")
            && let Some(i) = instruction(&d.join(".cursorrules"), Origin::Project, Load::Start)
        {
            here.push(i);
        }
        for mut i in here {
            let path = PathBuf::from(&i.path);
            if !trust.trusted {
                i.load = Load::Off;
                i.why = Some("waits for folder trust".into());
                push_instruction(&mut out, Some(i), Basis::Observed, SEEN);
            } else if git_root(dir).is_some() && gitignored(&root, d, &path) {
                i.load = Load::Off;
                i.why = Some("left out by .gitignore".into());
                push_instruction(&mut out, Some(i), Basis::Observed, SEEN);
            } else if i
                .target
                .as_ref()
                .is_some_and(|t| !Path::new(t).starts_with(&root))
            {
                i.load = Load::Off;
                i.why = Some("linked outside the repository, so not loaded at start".into());
                push_instruction(&mut out, Some(i), Basis::Inferred, "docs 12-project-rules");
            } else {
                push_instruction(&mut out, Some(i), Basis::Observed, SEEN);
            }
        }
    }
    // Folders below: read when the agent works there (docs
    // 12-project-rules), and only once the folder is trusted.
    for d in below(dir, 3, 4000) {
        for name in NAMED {
            if let Some(mut i) = instruction(&d.join(name), Origin::Project, Load::Later) {
                i.why = Some(format!(
                    "when it works in {}",
                    d.strip_prefix(dir).unwrap_or(&d).display()
                ));
                if !trust.trusted {
                    i.load = Load::Off;
                    i.why = Some("waits for folder trust".into());
                }
                push_instruction(&mut out, Some(i), Basis::Inferred, "docs 12-project-rules");
            }
        }
    }
    out
}

/// Cursor `*.mdc` rules directly in a rules folder, by frontmatter
/// (docs 12-project-rules).
fn cursor_rules(folder: &Path, origin: Origin) -> Vec<Instruction> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return vec![];
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "mdc") && p.is_file())
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|p| {
            let text = std::fs::read_to_string(&p).unwrap_or_default();
            let front = front_matter(&text);
            let mut i = instruction(&p, origin, Load::Start)?;
            if front.get("alwaysApply").map(String::as_str) == Some("true") {
                i.why = Some("a Cursor rule that always applies".into());
            } else if front.contains_key("globs") || front.contains_key("description") {
                i.load = Load::Later;
                i.why = Some(
                    "its description and path load; the model reads it when it applies".into(),
                );
            } else {
                i.load = Load::Off;
                i.why = Some(
                    "a Cursor rule with no alwaysApply, globs or description loads nothing".into(),
                );
            }
            Some(i)
        })
        .collect()
}

/// The skills under a skills folder, nested folders included. A skill's
/// name is its frontmatter `name` or its folder's.
fn scan_skills(folder: &Path, origin: Origin, depth: usize) -> Vec<SeenSkill> {
    let mut out = vec![];
    let Ok(entries) = std::fs::read_dir(folder) else {
        return out;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with('.') {
            continue;
        }
        if path.join("SKILL.md").is_file() {
            if let Some(s) = skill_file(&path.join("SKILL.md"), origin, &name) {
                out.push(s);
            }
        } else if path.is_dir() && depth < 6 {
            out.extend(scan_skills(&path, origin, depth + 1));
        }
    }
    out
}

fn skill_file(file: &Path, origin: Origin, folder_name: &str) -> Option<SeenSkill> {
    let text = std::fs::read_to_string(file).ok()?;
    let front = front_matter(&text);
    Some(SeenSkill {
        name: front
            .get("name")
            .filter(|n| !n.is_empty())
            .cloned()
            .unwrap_or_else(|| folder_name.to_owned()),
        description: front.get("description").cloned().unwrap_or_default(),
        path: shown(file),
        target: file.parent().and_then(target).map(|p| shown(&p)),
        origin,
        load: Load::Start,
        why: (front.get("disable-model-invocation").map(String::as_str) == Some("true"))
            .then(|| "only when asked for by name".to_owned()),
        ..SeenSkill::default()
    })
}

/// The slash commands in a `commands` folder: each `*.md` directly in it
/// (docs 08-skills).
fn commands_in(folder: &Path, origin: Origin) -> Vec<SeenSkill> {
    rule_files(folder)
        .into_iter()
        .filter_map(|command| {
            let stem = command
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let mut s = skill_file(&command, origin, &stem)?;
            s.why = Some(match s.why {
                Some(w) => format!("a slash command; {w}"),
                None => "a slash command".into(),
            });
            Some(s)
        })
        .collect()
}

fn skills(
    roots: &Roots,
    home: &Path,
    dir: &Path,
    project_dirs: &[PathBuf],
    trust: &Trust,
    layers: &[Layer],
) -> Vec<SeenSkill> {
    // Priority order (docs 08-skills): the folder, each parent to the
    // root, `[skills] paths` inside the repository, home, the rest of
    // `[skills] paths`, bundled. At each level `.grok`, `.agents`, then
    // the vendor folders while their cells are on.
    let mut all: Vec<SeenSkill> = vec![];
    for d in project_dirs.iter().rev() {
        for (folder, on) in [
            (d.join(".grok"), true),
            (d.join(".agents"), true),
            (d.join(".claude"), compat(roots, layers, "claude", "skills")),
            (d.join(".cursor"), compat(roots, layers, "cursor", "skills")),
        ] {
            if on {
                all.extend(scan_skills(&folder.join("skills"), Origin::Project, 0));
                all.extend(commands_in(&folder.join("commands"), Origin::Project));
            }
        }
    }
    let root = project_dirs
        .first()
        .cloned()
        .unwrap_or_else(|| dir.to_owned());
    let paths = decided(layers, &["skills", "paths"])
        .map(|(v, _)| strings(&v))
        .unwrap_or_default();
    let extra = |inside: bool, all: &mut Vec<SeenSkill>| {
        for written in &paths {
            let path = expand(roots, written);
            let path = if path.is_absolute() {
                path
            } else {
                dir.join(&path)
            };
            if path.starts_with(&root) != inside {
                continue;
            }
            if path.is_file() {
                let stem = path
                    .parent()
                    .and_then(Path::file_name)
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                if let Some(s) = skill_file(&path, Origin::User, &stem) {
                    all.push(s);
                }
            } else {
                all.extend(scan_skills(&path, Origin::User, 0));
            }
        }
    };
    extra(true, &mut all);
    // Home: `$GROK_HOME` itself, then the folders beside it.
    all.extend(scan_skills(&home.join("skills"), Origin::User, 0));
    all.extend(commands_in(&home.join("commands"), Origin::User));
    let user_home = &roots.home.dir;
    for (folder, on) in [
        (user_home.join(".agents"), true),
        (
            user_home.join(".claude"),
            compat(roots, layers, "claude", "skills"),
        ),
        (
            user_home.join(".cursor"),
            compat(roots, layers, "cursor", "skills"),
        ),
    ] {
        if on {
            all.extend(scan_skills(&folder.join("skills"), Origin::User, 0));
            all.extend(commands_in(&folder.join("commands"), Origin::User));
        }
    }
    extra(false, &mut all);
    let mut bundled = scan_skills(&home.join("bundled/skills"), Origin::Plugin, 0);
    for s in &mut bundled {
        s.why = Some("comes with Grok".into());
    }
    all.extend(bundled);

    let disabled = decided(layers, &["skills", "disabled"])
        .map(|(v, _)| strings(&v))
        .unwrap_or_default();
    let ignored: Vec<PathBuf> = decided(layers, &["skills", "ignore"])
        .map(|(v, _)| strings(&v).iter().map(|p| expand(roots, p)).collect())
        .unwrap_or_default();
    for s in &mut all {
        s.basis = Some(Basis::Inferred);
        if s.origin == Origin::Project && !trust.trusted {
            s.load = Load::Off;
            s.basis = Some(Basis::Observed);
            s.why = Some(format!("waits for folder trust; {SEEN}"));
        } else if disabled.contains(&s.name) {
            s.load = Load::Off;
            s.why = Some("disabled in the skills setting; docs 08-skills".into());
        } else if ignored.iter().any(|p| Path::new(&s.path).starts_with(p)) {
            s.load = Load::Off;
            s.why = Some("under a path the skills setting ignores; docs 08-skills".into());
        } else {
            s.why = Some(match s.why.take() {
                Some(w) => format!("{w}; docs 08-skills"),
                None => "docs 08-skills".into(),
            });
        }
    }
    // A higher-priority skill of the same name wins; one that is off
    // does not shadow the next (docs 08-skills).
    let mut seen: Vec<(String, String)> = vec![];
    for s in &mut all {
        if s.load == Load::Off {
            continue;
        }
        if let Some((_, first)) = seen.iter().find(|(n, _)| *n == s.name) {
            s.load = Load::Off;
            s.why = Some(format!("shadowed by {first}; docs 08-skills"));
        } else {
            seen.push((s.name.clone(), s.path.clone()));
        }
    }
    all
}

/// The hooks in a JSON file, matcher groups and Cursor's flat entries.
fn hooks_json(file: &Path, origin: Origin, notes: &mut Vec<String>) -> Vec<Hook> {
    let Some(v) = json_file(file, notes) else {
        return vec![];
    };
    hooks_value(&shown(file), origin, &v)
}

fn hooks_value(file: &str, origin: Origin, v: &Value) -> Vec<Hook> {
    let mut out = super::claude::hooks_in(file, origin, v, true);
    // Cursor's own entries sit straight under the event, no group.
    if let Some(events) = v["hooks"].as_object() {
        for (event, entries) in events {
            for (i, h) in entries.as_array().into_iter().flatten().enumerate() {
                if h.get("hooks").is_none() && h["command"].is_string() {
                    out.push(Hook {
                        event: event.clone(),
                        matcher: None,
                        kind: h["type"].as_str().unwrap_or("command").to_owned(),
                        run: h["command"].as_str().unwrap_or_default().to_owned(),
                        timeout: h["timeout"].as_u64(),
                        status: None,
                        file: file.to_owned(),
                        origin,
                        on: true,
                        note: Some("a Cursor entry".into()),
                        at: HookAt {
                            event: event.clone(),
                            group: 0,
                            index: i,
                            ..HookAt::default()
                        },
                        ..Hook::default()
                    });
                }
            }
        }
    }
    out
}

fn hooks_in_folder(folder: &Path, origin: Origin, notes: &mut Vec<String>) -> Vec<Hook> {
    let mut out = vec![];
    if let Ok(entries) = std::fs::read_dir(folder) {
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        for f in files {
            out.extend(hooks_json(&f, origin, notes));
        }
    }
    out
}

fn hooks(
    roots: &Roots,
    home: &Path,
    project_dirs: &[PathBuf],
    trust: &Trust,
    layers: &[Layer],
    notes: &mut Vec<String>,
) -> Vec<Hook> {
    let mut out: Vec<Hook> = vec![];
    // The user's own: `$GROK_HOME/hooks/*.json`, the config layers'
    // `[[hooks.<Event>]]`, and the vendor files while their cells are on.
    let mut own: Vec<Hook> = hooks_in_folder(&home.join("hooks"), Origin::User, notes);
    for layer in layers.iter().filter(|l| !l.project) {
        if layer.value["hooks"].is_object() {
            own.extend(hooks_value(
                &layer.file.path,
                layer.file.origin,
                &layer.value,
            ));
        }
    }
    let user_home = &roots.home.dir;
    if compat(roots, layers, "claude", "hooks") {
        for name in ["settings.json", "settings.local.json"] {
            own.extend(hooks_json(
                &user_home.join(".claude").join(name),
                Origin::User,
                notes,
            ));
        }
    }
    if compat(roots, layers, "cursor", "hooks") {
        own.extend(hooks_json(
            &user_home.join(".cursor/hooks.json"),
            Origin::User,
            notes,
        ));
    }
    for mut h in own {
        h.basis = Some(Basis::Inferred);
        if h.origin != Origin::Managed && !trust.trusted {
            // Headless counts the folder as trusted for the user's own
            // hooks; interactive waits (docs 10-hooks).
            h.on = false;
            h.modes = vec![Mode::Interactive];
            h.note = Some(
                "waits for folder trust interactively; a headless run runs it (docs 10-hooks)"
                    .into(),
            );
        } else {
            h.note = Some(match h.note {
                Some(n) => format!("{n}; docs 10-hooks"),
                None => "docs 10-hooks".into(),
            });
        }
        out.push(h);
    }
    // The project's, root down to the folder.
    for d in project_dirs {
        let mut here = hooks_in_folder(&d.join(".grok/hooks"), Origin::Project, notes);
        if compat(roots, layers, "claude", "hooks") {
            for name in ["settings.json", "settings.local.json"] {
                here.extend(hooks_json(
                    &d.join(".claude").join(name),
                    Origin::Project,
                    notes,
                ));
            }
        }
        if compat(roots, layers, "cursor", "hooks") {
            here.extend(hooks_json(
                &d.join(".cursor/hooks.json"),
                Origin::Project,
                notes,
            ));
        }
        for mut h in here {
            if trust.trusted {
                h.basis = Some(Basis::Inferred);
                h.note = Some(match h.note {
                    Some(n) => format!("{n}; docs 10-hooks"),
                    None => "docs 10-hooks".into(),
                });
            } else {
                h.on = false;
                h.basis = Some(Basis::Observed);
                h.note = Some(format!("waits for folder trust; {SEEN}"));
            }
            out.push(h);
        }
    }
    // The managed-only pin skips every hook outside managed policy
    // (docs 10-hooks).
    let pin = layers.iter().any(|l| {
        !l.project
            && (l.value["allow_managed_hooks_only"] == Value::Bool(true)
                || l.value["allowManagedHooksOnly"] == Value::Bool(true))
    });
    if pin {
        for h in &mut out {
            if h.origin != Origin::Managed {
                h.on = false;
                h.modes = vec![];
                h.note = Some(
                    "hooks outside managed policy are disabled by the allow_managed_hooks_only pin (docs 10-hooks)"
                        .into(),
                );
            }
        }
    }
    out
}

/// Every setting each layer makes, but hooks and servers (shown as
/// those). Objects are opened one level. A later layer's value wins;
/// lists merge, so none is overridden. A project's layer loads only
/// some sections, and some of those only in a trusted folder.
fn settings(layers: &[Layer], trusted: bool) -> Vec<Setting> {
    const PROJECT_LOADS: &[&str] = &["mcp_servers", "plugins", "env", "permission", "mcp"];
    let mut out: Vec<Setting> = vec![];
    for layer in layers {
        let Some(map) = layer.value.as_object() else {
            continue;
        };
        for (key, value) in map {
            if key == "hooks" || key == "mcp_servers" {
                continue;
            }
            let why = if layer.project && !PROJECT_LOADS.contains(&key.as_str()) {
                Some("a project config loads only its mcp_servers, plugins, env, permission and mcp sections (docs 05-configuration)".into())
            } else if layer.project
                && !trusted
                && matches!(key.as_str(), "env" | "permission" | "mcp")
            {
                Some("waits for folder trust (docs 05-configuration)".into())
            } else {
                None
            };
            let add = |key: String, value: &Value, out: &mut Vec<Setting>| {
                out.push(Setting {
                    key,
                    value: value.clone(),
                    file: layer.file.path.clone(),
                    origin: layer.file.origin,
                    overridden: why.is_some(),
                    why: why.clone().or_else(|| Some("docs 05-configuration".into())),
                    basis: Some(Basis::Inferred),
                    ..Setting::default()
                });
            };
            match value.as_object() {
                Some(inner) if !inner.is_empty() => {
                    for (k, x) in inner {
                        add(format!("{key}.{k}"), x, &mut out);
                    }
                }
                _ => add(key.clone(), value, &mut out),
            }
        }
    }
    let n = out.len();
    for i in 0..n {
        if out[i].overridden || out[i].value.is_array() {
            continue;
        }
        out[i].overridden = out[i + 1..]
            .iter()
            .any(|s| s.key == out[i].key && !s.overridden);
    }
    out
}

fn servers(
    roots: &Roots,
    dir: &Path,
    project_dirs: &[PathBuf],
    trust: &Trust,
    layers: &[Layer],
    notes: &mut Vec<String>,
) -> Vec<Server> {
    // In priority order, highest first (docs 07-mcp-servers): the
    // project config chain deepest first, the user's and managed
    // config, Claude's, Cursor's, then `.mcp.json`. A project's server
    // waits for folder trust; `inspect` lists it anyway (1.0.116), so
    // its state here rests on the docs, not the listing.
    let disabled = decided(layers, &["disabled_mcp_servers"])
        .map(|(v, _)| strings(&v))
        .unwrap_or_default();
    let mut out: Vec<Server> = vec![];
    let add =
        |name: &str, v: &Value, file: &Path, origin: Origin, waits: bool, out: &mut Vec<Server>| {
            let off = v["enabled"] == Value::Bool(false);
            out.push(Server {
                name: name.to_owned(),
                run: super::claude::server_run(v),
                file: shown(file),
                origin,
                on: !off && !waits,
                why: Some(if waits {
                    "waits for folder trust (docs 07-mcp-servers)".into()
                } else if off {
                    "enabled is false (docs 07-mcp-servers)".into()
                } else {
                    "docs 07-mcp-servers".into()
                }),
                basis: Some(Basis::Inferred),
                ..Server::default()
            });
        };
    for layer in layers.iter().rev().filter(|l| l.project) {
        for (name, v) in layer.value["mcp_servers"].as_object().into_iter().flatten() {
            add(
                name,
                v,
                Path::new(&layer.file.path),
                Origin::Project,
                !trust.trusted,
                &mut out,
            );
        }
    }
    for layer in layers.iter().rev().filter(|l| !l.project) {
        for (name, v) in layer.value["mcp_servers"].as_object().into_iter().flatten() {
            add(
                name,
                v,
                Path::new(&layer.file.path),
                layer.file.origin,
                false,
                &mut out,
            );
        }
    }
    let user_home = &roots.home.dir;
    if compat(roots, layers, "claude", "mcps") {
        let file = user_home.join(".claude.json");
        if let Some(v) = json_file(&file, notes) {
            for (name, s) in v["mcpServers"].as_object().into_iter().flatten() {
                add(name, s, &file, Origin::User, false, &mut out);
            }
        }
    }
    if compat(roots, layers, "cursor", "mcps") {
        for (file, origin, waits) in [
            (
                dir.join(".cursor/mcp.json"),
                Origin::Project,
                !trust.trusted,
            ),
            (user_home.join(".cursor/mcp.json"), Origin::User, false),
        ] {
            if let Some(v) = json_file(&file, notes) {
                for (name, s) in v["mcpServers"].as_object().into_iter().flatten() {
                    add(name, s, &file, origin, waits, &mut out);
                }
            }
        }
    }
    for d in project_dirs.iter().rev() {
        let file = d.join(".mcp.json");
        if let Some(v) = json_file(&file, notes) {
            for (name, s) in v["mcpServers"].as_object().into_iter().flatten() {
                add(name, s, &file, Origin::Project, !trust.trusted, &mut out);
            }
        }
    }
    // The first server of a name that is on wins; one that waits for
    // trust does not shadow the user's. The disabled list switches a
    // name off wherever it is set.
    let mut winners: Vec<String> = vec![];
    for s in &mut out {
        if disabled.contains(&s.name) {
            s.on = false;
            s.why = Some("named in disabled_mcp_servers (docs 07-mcp-servers)".into());
            continue;
        }
        if !s.on {
            continue;
        }
        if winners.contains(&s.name) {
            s.on = false;
            s.why = Some(
                "a server of the same name from a higher-priority source wins (docs 07-mcp-servers)"
                    .into(),
            );
        } else {
            winners.push(s.name.clone());
        }
    }
    out
}

fn facts(roots: &Roots, home: &Path, trust: &Trust, layers: &[Layer]) -> Vec<Fact> {
    let mut out = vec![Fact {
        about: "trust".into(),
        value: Some(if trust.ungated {
            "folder trust off".into()
        } else if trust.trusted {
            "trusted".into()
        } else {
            "not trusted".into()
        }),
        basis: Basis::Inferred,
        from: trust.from.clone(),
        why: Some(trust.why.clone()),
        modes: vec![],
    }];
    match decided(layers, &["models", "default"]) {
        Some((v, from)) => out.push(Fact {
            about: "model".into(),
            value: v.as_str().map(str::to_owned),
            basis: Basis::Inferred,
            from,
            why: Some("the models default; a --model flag or a pick in the session can change it (docs 05-configuration)".into()),
            modes: vec![],
        }),
        None => out.push(Fact {
            about: "model".into(),
            value: None,
            basis: Basis::Unknown,
            from: shown(&home.join("config.toml")),
            why: Some("no models default is set, and the built-in or remote default is in no file here (docs 05-configuration)".into()),
            modes: vec![],
        }),
    }
    if let Some((v, from)) = decided(layers, &["agent", "name"]) {
        out.push(Fact {
            about: "profile".into(),
            value: v.as_str().map(str::to_owned),
            basis: Basis::Inferred,
            from,
            why: Some("the agent name (docs 05-configuration)".into()),
            modes: vec![],
        });
    }
    if roots.env.contains_key("GROK_CONFIG") || roots.env.contains_key("GROK_CONFIG_PATH") {
        out.push(Fact {
            about: "override".into(),
            value: Some("a config overlay is set".into()),
            basis: Basis::Unknown,
            from: if roots.env.contains_key("GROK_CONFIG") {
                "GROK_CONFIG".into()
            } else {
                "GROK_CONFIG_PATH".into()
            },
            why: Some("the overlay's soft settings are not read here, and a terminal has its own environment (docs 05-configuration)".into()),
            modes: vec![],
        });
    }
    out.push(Fact {
        about: "mcp".into(),
        value: Some(
            "stdio, HTTP and SSE servers; their tools are discovered when a session starts".into(),
        ),
        basis: Basis::Inferred,
        from: "docs/user-guide/07-mcp-servers.md".into(),
        why: None,
        modes: vec![],
    });
    out.push(Fact {
        about: "mode".into(),
        value: None,
        basis: Basis::Unknown,
        from: "docs/user-guide/15-agent-mode.md".into(),
        why: Some("the relay (agent stdio and daemon) route was not observed; interactive and headless differ on the user's own hooks in an untrusted folder (docs 10-hooks)".into()),
        modes: vec![Mode::Relay],
    });
    out
}
