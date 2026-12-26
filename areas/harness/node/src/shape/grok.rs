//! What Grok Build reads, from its bundled user guide (`docs/user-guide`:
//! 05-configuration, 07-mcp-servers, 08-skills, 10-hooks, 12-project-rules,
//! 22-permissions-and-safety, 26-config-reference) and checked with
//! `grok inspect --json` in scratch folders, signed out, and with real
//! `grok -p` requests against a made-up local model, where hooks and
//! servers only write down that they started. The two differ, and where
//! they do the request wins: the order of the instructions, a project
//! skill linked outside the repository, a skill with no ASCII letter
//! or digit in name or folder, a project hook source linked outside
//! the repository, and which server wins a name in an untrusted folder
//! all rest on requests, not on `inspect`, which shows each of them
//! the other way. The program
//! reports `grokVersion` 2.0.25 and public version 1.0.116; both names
//! are the same build. Each thing says which of the two its state rests
//! on, in its basis; the guide section a rule comes from is named beside
//! the code, not in the answer.
//!
//! Folder trust gates the project together: its instructions, skills,
//! hooks and repo-local MCP servers load only in a trusted folder, and
//! the user's own hooks wait for trust in an interactive session but run
//! headless (10-hooks). A grant is `[folders."<path>"] trusted = true` in
//! `$GROK_HOME/trusted_folders.toml`, and Grok looks up exactly one key:
//! the repository root (the main checkout, for a worktree), or outside a
//! repository exactly the launch folder, paths resolved first. No
//! nearest grant above the folder counts. `GROK_FOLDER_TRUST` alone
//! decides when it is set; else `[folder_trust] enabled = false` in a
//! config file ungates all of it. A requirements file never ungates: it
//! only locks trust on, and one that cannot be read, or whose value is
//! not a boolean, keeps trust on too.
//!
//! When the repository is rooted at home or above it, at `/`, or at or
//! above the shared temporary folder, the launch folder is the only
//! project folder and the trust key, and starting in home, `/` or the
//! temporary folder itself reads no project hooks (10-hooks).
//!
//! Instructions, in the order the model gets them: the project's
//! first, its `.cursorrules`, then every folder from the repository
//! root down to the folder (only the folder outside a repository),
//! its named files, `.claude/CLAUDE*.md` and rules directories,
//! Cursor's `*.md` and `*.mdc` sorted together; then the user's,
//! `$GROK_HOME`, then `~/.claude` and `~/.cursor` while their
//! compatibility cells are on, then `[paths] extra_rule_dirs`, each
//! its named files then `rules/*.md`. The guide and `grok inspect
//! --json` list the user's first; the order here, the project's under
//! `<always_applied_workspace_rules>` and the user's under
//! `<user_rules>`, was seen in a real request of `grok -p` only, not
//! in an interactive session. Files `.gitignore` leaves out are
//! skipped, and a project file linked outside the repository, or
//! outside the launch folder where there is no repository, is not
//! loaded at start (12-project-rules).
//! The same file under two names loads once, under a name that loads:
//! the user's `AGENTS.md` linked to a trusted project's is counted
//! once, as the project's, and as the user's while the project waits
//! for trust. Grok also follows the user's
//! `core.excludesFile`; that is not read here, and a note says so when
//! `~/.gitconfig` sets one.
//!
//! Configuration layers, lowest first: `managed_config.toml` (`/etc/grok`,
//! then `$GROK_HOME`), `$GROK_HOME/config.toml`, each `.grok/config.toml`
//! from the root down (only its `[mcp_servers]`, `[plugins]`, `[env]`,
//! `[permission]` and `[mcp]` load, and those but `[mcp_servers]` and
//! `[plugins]` only when trusted), then `requirements.toml`
//! (`$GROK_HOME`, then `/etc/grok`), which clamps the rest
//! (05-configuration). Tables merge down to their values; a later list
//! replaces an earlier one, except permission rules, which are joined
//! (22-permissions-and-safety). Remote settings, MDM and experiments
//! can change all of this and are in no file here, so they are named in
//! a note. Plugins' skills, hooks and servers are not shown either.
//! Claude's permission rules do reach Grok and are shown as settings,
//! from `settings.json` and `settings.local.json`, the user's and each
//! project's. Claude's servers are the top level of `~/.claude.json`
//! and the launch folder's own entry under its `projects`, and the
//! project's `.mcp.json` files. When `[claude_compat] imported` is
//! true in `$GROK_HOME/config.toml`, the one file Grok takes it from and
//! where `/import-claude` writes it, Grok no longer reads Claude's
//! servers, the hooks in Claude's `settings.json` and
//! `settings.local.json` files, or the `allow` rules and
//! `defaultMode` in them; `deny` and `ask` still hold, and Claude's
//! instructions, skills and commands still load (07-mcp-servers,
//! 22-permissions-and-safety, and `inspect` for the
//! hooks and `~/.claude.json`).
//!
//! Hook event names are read as Grok reads them: Cursor's camelCase
//! names, the snake_case names and `SubagentEnd` are Grok's own events
//! under other spellings (10-hooks); the name as written stays in the
//! hook's place in its file.
//!
//! Not told here: a requirements entry for a server with only a timeout
//! is shown in place of the user's, though Grok merges the two and runs
//! the user's command; a skill or hook found through `[skills] paths` or
//! `hooks-paths` does not say which file named its folder; a `!AGENTS.md`
//! in a subfolder's `.gitignore` is taken to undo the root's, which it
//! does not in Grok.
//!
//! Checking this reader against Grok itself needs no sign-in: make a
//! scratch home and project, run `grok inspect --json` in the project
//! with `HOME` and `GROK_HOME` pointed at the scratch home, and compare
//! its instructions, skills, hooks and servers with this reader's
//! answer for the same folders, trusted and not. Its limits: `inspect`
//! shows what would load, not what a model got. It lists the
//! instructions the other way round from a request, the user's first;
//! it lists an untrusted project's MCP servers, which the guide says
//! wait for trust; it leaves out a skill with no ASCII letter or digit
//! in name or folder, which a request carries; it lists a project
//! skill linked outside the repository, which a request does not
//! carry; and it lists every hook without an error where a project
//! hook source linked outside the repository stops every hook in a
//! real run. It does not show the managed-only hooks pin in JSON
//! either. Those five rest on `grok -p` requests against a made-up
//! local model, not on `inspect`.

use super::{
    Recorder, Roots, ancestors, below, canonical, front_matter, git_root, ignored_by, instruction,
    leaves, main_root, odd, shown, target,
};
use ahjo_harness_contract::shape::{
    Basis, Fact, Hook, HookAt, Instruction, Load, Mode, Origin, SeenSkill, Server, Setting, Shape,
    Source, events,
};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The version the rules here were checked with, as it gives it itself.
pub const CHECKED: &str = "2.0.25";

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

/// How the reason ends for a hook of the user's in a folder not trusted.
const HEADLESS: &str = "; a headless run runs it";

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

/// A configuration layer: its file, its value, and what kind it is. A
/// project's layer loads only some sections, some only when trusted. A
/// requirements layer clamps the rest and never ungates folder trust.
struct Layer {
    file: Source,
    value: Value,
    project: bool,
    requirements: bool,
    /// Under `/etc/grok`: the administrator's, which the managed-only
    /// hooks pin exempts.
    etc: bool,
}

/// The value of `key` that wins among the layers that load it, and the
/// file that sets it. A project's layer loads no general setting.
fn decided(layers: &[Layer], key: &[&str]) -> Option<(Value, String)> {
    layers.iter().rev().filter(|l| !l.project).find_map(|l| {
        let v = key.iter().fold(&l.value, |v, k| &v[*k]);
        (!v.is_null()).then(|| (v.clone(), l.file.path.clone()))
    })
}

/// As [`decided`], leaving requirements files out: they never switch
/// folder trust off (10-hooks).
fn decided_plain(layers: &[Layer], key: &[&str]) -> Option<(Value, String)> {
    layers
        .iter()
        .rev()
        .filter(|l| !l.project && !l.requirements)
        .find_map(|l| {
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

/// Whether a compatibility cell is on, and what decided it: its
/// variable, then the user's `[compat.<vendor>]`, then on
/// (05-configuration).
fn compat(roots: &Roots, layers: &[Layer], vendor: &str, surface: &str) -> (bool, Option<String>) {
    let var = format!(
        "GROK_{}_{}_ENABLED",
        vendor.to_uppercase(),
        surface.to_uppercase()
    );
    if let Some(v) = roots.env.get(&var) {
        return (
            !matches!(v.as_str(), "0" | "false" | "no" | "off"),
            Some(var),
        );
    }
    match decided(layers, &["compat", vendor, surface]) {
        Some((v, file)) => (v.as_bool().unwrap_or(true), Some(file)),
        None => (true, None),
    }
}

fn compat_on(roots: &Roots, layers: &[Layer], vendor: &str, surface: &str) -> bool {
    compat(roots, layers, vendor, surface).0
}

/// A cell that is off removes what is there with no word at all unless
/// this says so, naming what switched it off.
fn compat_note(
    rec: &mut Recorder,
    roots: &Roots,
    layers: &[Layer],
    vendor: &str,
    surface: &str,
    there: bool,
    what: &str,
) {
    let (on, by) = compat(roots, layers, vendor, surface);
    if !on && there {
        rec.notes.push(format!(
            "{what} are switched off by {}",
            by.unwrap_or_else(|| "the compatibility setting".into())
        ));
    }
}

/// The user's file when it sets `[claude_compat] imported = true`:
/// Grok then reads no Claude servers or hooks and drops Claude's
/// `allow` rules and `defaultMode` (see the module note).
fn claude_imported(layers: &[Layer]) -> Option<String> {
    let user = layers.iter().find(|l| l.file.origin == Origin::User)?;
    (user.value["claude_compat"]["imported"] == Value::Bool(true)).then(|| user.file.path.clone())
}

/// How the folder stands with folder trust, and what decided it.
struct Trust {
    trusted: bool,
    /// Folder trust itself is switched off, so nothing is gated.
    ungated: bool,
    from: String,
    why: String,
    /// The folder-trust store, named in every reason that rests on it.
    store: PathBuf,
}

impl Trust {
    /// The reason a project thing waits, naming the store it rests on.
    fn waits(&self) -> String {
        format!("waits for folder trust; no grant in {}", shown(&self.store))
    }
}

/// `key` is the one path Grok looks up in the store (see the module
/// note). `requirements` is each requirements file and whether it read.
fn trust(
    rec: &mut Recorder,
    roots: &Roots,
    home: &Path,
    dir: &Path,
    key: &Path,
    layers: &[Layer],
    requirements: &[(PathBuf, bool)],
) -> Trust {
    let store = home.join("trusted_folders.toml");
    // A requirements file locks trust on when it says so, when it cannot
    // be read, and when its value is not a boolean (10-hooks).
    let locked = requirements
        .iter()
        .any(|(path, read)| path.is_file() && !read)
        || layers.iter().filter(|l| l.requirements).any(|l| {
            let v = &l.value["folder_trust"]["enabled"];
            !v.is_null() && v.as_bool() != Some(false)
        });
    // The variable alone decides when it is set; else the config files,
    // requirements files left out (10-hooks).
    let (off, off_from) = match roots.env.get("GROK_FOLDER_TRUST") {
        // An empty value counts as unset (seen in `inspect`).
        Some(v) if !v.is_empty() => (
            matches!(v.as_str(), "0" | "false" | "no" | "off"),
            Some("GROK_FOLDER_TRUST".to_owned()),
        ),
        _ => match decided_plain(layers, &["folder_trust", "enabled"]) {
            Some((v, file)) => (v == Value::Bool(false), Some(file)),
            None => (false, None),
        },
    };
    if off && !locked {
        return Trust {
            trusted: true,
            ungated: true,
            from: off_from.unwrap_or_else(|| shown(&store)),
            why: "folder trust is switched off, so nothing waits for it".into(),
            store,
        };
    }
    // Home and the filesystem root count as trusted (10-hooks).
    if canonical(dir) == canonical(&roots.home.dir) || dir.parent().is_none() {
        return Trust {
            trusted: true,
            ungated: false,
            from: shown(&store),
            why: "the home folder and the filesystem root count as trusted".into(),
            store,
        };
    }
    let grants = rec.toml(&store, Origin::User, false);
    let mut decided_grant: Option<bool> = None;
    if let Some(folders) = grants.as_ref().and_then(|g| g["folders"].as_object()) {
        for (path, grant) in folders {
            if canonical(Path::new(path)) == key
                && let Some(t) = grant["trusted"].as_bool()
            {
                decided_grant = Some(t);
            }
        }
    }
    Trust {
        trusted: decided_grant == Some(true),
        ungated: false,
        from: shown(&store),
        why: match decided_grant {
            Some(true) => format!("a grant for {} in the folder-trust store", shown(key)),
            Some(false) => format!(
                "the folder-trust store records {} as not trusted",
                shown(key)
            ),
            None => format!(
                "no grant for {} in the folder-trust store, and an untrusted folder's project files do not load",
                shown(key)
            ),
        },
        store,
    }
}

/// Where the project is read from, which path trust is looked up by, and
/// whether project hooks are read at all.
struct Scope {
    project_dirs: Vec<PathBuf>,
    trust_key: PathBuf,
    no_project_hooks: bool,
    /// The repository root, when there is one, for `.gitignore` and
    /// links out of it.
    repo: Option<PathBuf>,
}

fn scope(roots: &Roots, dir: &Path, root: Option<&Path>) -> Scope {
    let home = canonical(&roots.home.dir);
    let temp = canonical(
        &roots
            .env
            .get("TMPDIR")
            .map(|d| expand(roots, d))
            .unwrap_or_else(|| PathBuf::from("/tmp")),
    );
    let here = canonical(dir);
    let no_project_hooks = here == home || here.parent().is_none() || here == temp;
    let Some(root) = root else {
        return Scope {
            project_dirs: vec![dir.to_owned()],
            trust_key: here,
            no_project_hooks,
            repo: None,
        };
    };
    let root_real = canonical(root);
    // A repository rooted at home or above it, at `/`, or at or above
    // the shared temporary folder: the launch folder alone is the
    // project, and the trust key (10-hooks).
    let shared = root_real.parent().is_none()
        || home.starts_with(&root_real)
        || temp.starts_with(&root_real);
    if shared {
        return Scope {
            project_dirs: vec![dir.to_owned()],
            trust_key: here,
            no_project_hooks,
            repo: Some(root.to_owned()),
        };
    }
    Scope {
        project_dirs: ancestors(dir)
            .into_iter()
            .filter(|d| d.starts_with(root))
            .collect(),
        trust_key: canonical(&main_root(root)),
        no_project_hooks,
        repo: Some(root.to_owned()),
    }
}

pub fn read(roots: &Roots, dir: &Path) -> Shape {
    let mut shape = Shape::default();
    let mut rec = Recorder::default();
    let home = grok_home(roots);
    let root = git_root(dir);
    shape.root = root.as_ref().map(|r| shown(r));
    let scope = scope(roots, dir, root.as_deref());

    let etc = roots.etc.join("grok");
    let mut layer_paths: Vec<(PathBuf, Origin, bool, bool, bool)> = vec![
        (
            etc.join("managed_config.toml"),
            Origin::Managed,
            false,
            false,
            true,
        ),
        (
            home.join("managed_config.toml"),
            Origin::Managed,
            false,
            false,
            false,
        ),
        (home.join("config.toml"), Origin::User, false, false, false),
    ];
    for d in &scope.project_dirs {
        layer_paths.push((
            d.join(".grok/config.toml"),
            Origin::Project,
            true,
            false,
            false,
        ));
    }
    layer_paths.push((
        home.join("requirements.toml"),
        Origin::Managed,
        false,
        true,
        false,
    ));
    layer_paths.push((
        etc.join("requirements.toml"),
        Origin::Managed,
        false,
        true,
        true,
    ));
    let mut layers: Vec<Layer> = vec![];
    let mut requirements: Vec<(PathBuf, bool)> = vec![];
    let mut seen_layers: BTreeSet<String> = BTreeSet::new();
    for (path, origin, project, is_requirements, is_etc) in layer_paths {
        // The same file reached twice, as home's config is from home
        // itself, is one layer.
        if !seen_layers.insert(shown(&canonical(&path))) {
            continue;
        }
        let value = rec.toml(&path, origin, false);
        if is_requirements {
            requirements.push((path.clone(), value.is_some()));
        }
        if let Some(value) = value {
            layers.push(Layer {
                file: Source {
                    path: shown(&path),
                    origin,
                    present: true,
                    hooks: false,
                },
                value,
                project,
                requirements: is_requirements,
                etc: is_etc,
            });
        }
    }
    // Where a new setting would go, present or not.
    rec.record(&home.join("config.toml"), Origin::User, true, true);
    rec.record(&dir.join(".grok/config.toml"), Origin::Project, false, true);

    let trust = trust(
        &mut rec,
        roots,
        &home,
        dir,
        &scope.trust_key,
        &layers,
        &requirements,
    );
    shape.instructions = instructions(&mut rec, roots, &home, dir, &scope, &trust, &layers);
    shape.skills = skills(&mut rec, roots, &home, dir, &scope, &trust, &layers);
    shape.hooks = hooks(&mut rec, roots, &home, &scope, &trust, &layers);
    shape.settings = settings(&mut rec, roots, &scope, &trust, &layers);
    shape.servers = servers(&mut rec, roots, dir, &scope, &trust, &layers);
    shape.facts = facts(roots, &home, &trust, &layers);
    let disabled_hooks = home.join("disabled-hooks");
    if disabled_hooks.is_file() {
        rec.record(&disabled_hooks, Origin::User, true, false);
        rec.notes.push(format!(
            "A disabled-hooks file is present at {}; which hooks it disables cannot be told from it here",
            shown(&disabled_hooks)
        ));
    }
    plugins_note(&mut rec, roots, &home, &layers);
    let gitconfig = roots.home.dir.join(".gitconfig");
    if scope.repo.is_some() && gitconfig_sets_excludes(&gitconfig) {
        rec.notes.push(format!(
            "Grok also follows core.excludesFile in {}; it is not read here, so a file it leaves out may be shown as loading",
            shown(&gitconfig)
        ));
    }
    rec.notes.push(
        "Remote settings, MDM and experiments can change this and are in no file here".into(),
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

/// Whether `~/.gitconfig` sets `core.excludesFile`, the one setting
/// the note in `read` is about. A plain scan: sections and keys as Git
/// writes them, comments left out.
fn gitconfig_sets_excludes(path: &Path) -> bool {
    let Ok(text) = super::reading::text(path) else {
        return false;
    };
    let mut core = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            core = line
                .trim_start_matches('[')
                .split([' ', ']', '"'])
                .next()
                .is_some_and(|name| name.eq_ignore_ascii_case("core"));
        } else if core
            && line
                .split(['=', ' ', '\t'])
                .next()
                .is_some_and(|key| key.eq_ignore_ascii_case("excludesFile"))
        {
            return true;
        }
    }
    false
}

/// Plugins' skills, hooks and servers are not shown; when plugins may
/// be on, say so and name what says it. Claude's enabled plugins load
/// in Grok too (08-skills).
fn plugins_note(rec: &mut Recorder, roots: &Roots, home: &Path, layers: &[Layer]) {
    let mut by: Vec<String> = vec![];
    for key in [["plugins", "enabled"], ["plugins", "paths"]] {
        if let Some((_, file)) = decided(layers, &key)
            && !by.contains(&file)
        {
            by.push(file);
        }
    }
    let installed = home.join("installed-plugins");
    if installed.is_dir() {
        by.push(shown(&installed));
    }
    let claude_settings = roots.home.dir.join(".claude/settings.json");
    if let Some(v) = rec.json(&claude_settings, Origin::User, true)
        && v["enabledPlugins"]
            .as_object()
            .is_some_and(|m| m.values().any(|x| x == &Value::Bool(true)))
    {
        by.push(shown(&claude_settings));
    }
    if !by.is_empty() {
        rec.notes.push(format!(
            "Plugins may be on, by {}; their skills, hooks and servers are not shown",
            by.join("; ")
        ));
    }
}

/// How much of a file loads, for the same file reached under two
/// names: the name that loads more is the one shown.
fn load_rank(load: Load) -> u8 {
    match load {
        Load::Start => 2,
        Load::Later => 1,
        Load::Off => 0,
    }
}

/// The file an instruction names, links followed: two names for one
/// file have the same one.
fn real_path(i: &Instruction) -> String {
    shown(&canonical(Path::new(&i.path)))
}

/// The same file reached twice loads once, under the first name checked
/// that loads (12-project-rules; the same of hook files, 10-hooks): a
/// name that is off, as a `CLAUDE.md` linked to `AGENTS.md` and left
/// out by `.gitignore` is, does not keep the loading name out.
fn push_instruction(out: &mut Vec<Instruction>, i: Option<Instruction>, basis: Basis) {
    if let Some(mut i) = i {
        i.basis = Some(basis);
        // An instruction file with nothing but white space in it is
        // not sent (seen in a request).
        let blank = || super::reading::text(Path::new(&i.path)).is_ok_and(|t| t.trim().is_empty());
        if i.load != Load::Off && (i.bytes == 0 || blank()) {
            i.load = Load::Off;
            i.why = Some("empty, so not sent".into());
            i.basis = Some(Basis::Observed);
        }
        let real = real_path(&i);
        match out.iter_mut().find(|o| real_path(o) == real) {
            Some(o) if load_rank(i.load) > load_rank(o.load) => *o = i,
            Some(_) => {}
            None => out.push(i),
        }
    }
}

/// The rule files directly in a folder, alphabetical. Cursor's `*.md`
/// and `*.mdc` sort together; a `*.mdc` loads by its frontmatter
/// (12-project-rules).
fn rule_instructions(
    folder: &Path,
    origin: Origin,
    cursor: bool,
    notes: &mut Vec<String>,
) -> Vec<Instruction> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return vec![];
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.extension()
                .is_some_and(|x| x == "md" || (cursor && x == "mdc"))
        })
        .filter(|p| {
            notes.extend(odd(p));
            p.is_file()
        })
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|p| {
            let mut i = instruction(&p, origin, Load::Start)?;
            if p.extension().is_some_and(|x| x == "mdc") {
                let text = super::reading::text(&p).unwrap_or_default();
                let front = front_matter(&text);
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
                        "a Cursor rule with no alwaysApply, globs or description loads nothing"
                            .into(),
                    );
                }
            }
            Some(i)
        })
        .collect()
}

fn any_there(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| p.exists())
}

fn instructions(
    rec: &mut Recorder,
    roots: &Roots,
    home: &Path,
    dir: &Path,
    scope: &Scope,
    trust: &Trust,
    layers: &[Layer],
) -> Vec<Instruction> {
    // The user's and the project's are gathered apart and joined at
    // the end, the project's first: that is the order a request
    // carries them in, though `inspect` lists the user's first (see
    // the module note).
    let mut user: Vec<Instruction> = vec![];
    // Home sources, in table order (12-project-rules).
    let user_home = &roots.home.dir;
    let mut home_sources: Vec<(PathBuf, Basis)> = vec![(home.to_owned(), Basis::Observed)];
    if compat_on(roots, layers, "claude", "agents") || compat_on(roots, layers, "claude", "rules") {
        home_sources.push((user_home.join(".claude"), Basis::Observed));
    }
    if compat_on(roots, layers, "cursor", "agents") || compat_on(roots, layers, "cursor", "rules") {
        home_sources.push((user_home.join(".cursor"), Basis::Inferred));
    }
    for vendor in ["claude", "cursor"] {
        let folder = user_home.join(format!(".{vendor}"));
        compat_note(
            rec,
            roots,
            layers,
            vendor,
            "agents",
            any_there(&NAMED.iter().map(|n| folder.join(n)).collect::<Vec<_>>()),
            &format!("{vendor}'s instruction files"),
        );
        compat_note(
            rec,
            roots,
            layers,
            vendor,
            "rules",
            folder.join("rules").is_dir(),
            &format!("{vendor}'s rules"),
        );
    }
    for (folder, basis) in &home_sources {
        let vendor = folder
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .trim_start_matches('.')
            .to_owned();
        let agents_on = *folder == home || compat_on(roots, layers, &vendor, "agents");
        let rules_on = *folder == home || compat_on(roots, layers, &vendor, "rules");
        if agents_on {
            for name in NAMED {
                push_instruction(
                    &mut user,
                    instruction(&folder.join(name), Origin::User, Load::Start),
                    *basis,
                );
            }
        }
        if rules_on {
            let cursor = vendor == "cursor";
            let rules = folder.join("rules");
            for rule in rule_instructions(&rules, Origin::User, cursor, &mut rec.notes) {
                push_instruction(&mut user, Some(rule), *basis);
            }
        }
    }
    // `[paths] extra_rule_dirs`: every `*.md` directly inside, whatever
    // the trust (12-project-rules).
    if let Some((dirs, from)) = decided(layers, &["paths", "extra_rule_dirs"]) {
        for written in strings(&dirs) {
            if !written.starts_with('/') && !written.starts_with("~/") {
                continue;
            }
            let folder = expand(roots, &written);
            for rule in rule_instructions(&folder, Origin::User, false, &mut rec.notes) {
                let mut rule = rule;
                rule.from = Some(from.clone());
                push_instruction(&mut user, Some(rule), Basis::Inferred);
            }
        }
    }
    // The project: `.cursorrules` first of its files, then root down to
    // the folder.
    let mut project: Vec<Instruction> = vec![];
    let project_root = scope
        .project_dirs
        .first()
        .cloned()
        .unwrap_or_else(|| dir.to_owned());
    let mut here: Vec<(Instruction, PathBuf)> = vec![];
    if compat_on(roots, layers, "cursor", "rules")
        && let Some(i) = instruction(
            &project_root.join(".cursorrules"),
            Origin::Project,
            Load::Start,
        )
    {
        here.push((i, project_root.clone()));
    }
    compat_note(
        rec,
        roots,
        layers,
        "cursor",
        "rules",
        project_root.join(".cursorrules").is_file(),
        "Cursor's project rules",
    );
    compat_note(
        rec,
        roots,
        layers,
        "claude",
        "agents",
        scope
            .project_dirs
            .iter()
            .any(|d| d.join(".claude/CLAUDE.md").is_file()),
        "Claude's project instruction files",
    );
    for d in &scope.project_dirs {
        for name in NAMED {
            if let Some(i) = instruction(&d.join(name), Origin::Project, Load::Start) {
                here.push((i, d.clone()));
            }
        }
        if compat_on(roots, layers, "claude", "agents") {
            for name in ["CLAUDE.md", "CLAUDE.local.md"] {
                if let Some(i) =
                    instruction(&d.join(".claude").join(name), Origin::Project, Load::Start)
                {
                    here.push((i, d.clone()));
                }
            }
        }
        for (folder, on, cursor) in [
            (d.join(".grok/rules"), true, false),
            (
                d.join(".claude/rules"),
                compat_on(roots, layers, "claude", "rules"),
                false,
            ),
            (
                d.join(".cursor/rules"),
                compat_on(roots, layers, "cursor", "rules"),
                true,
            ),
        ] {
            if on {
                for rule in rule_instructions(&folder, Origin::Project, cursor, &mut rec.notes) {
                    here.push((rule, d.clone()));
                }
            }
        }
    }
    for (mut i, folder) in here {
        let path = PathBuf::from(&i.path);
        if !trust.trusted {
            i.load = Load::Off;
            i.why = Some(trust.waits());
            push_instruction(&mut project, Some(i), Basis::Observed);
        } else if let Some(repo) = &scope.repo
            && let Some(by) = ignored_by(
                &ancestors(&folder)
                    .into_iter()
                    .filter(|d| d.starts_with(repo))
                    .map(|d| {
                        let f = d.join(".gitignore");
                        (d, f)
                    })
                    .collect::<Vec<_>>(),
                &path,
                false,
            )
        {
            i.load = Load::Off;
            i.why = Some(format!("left out by {}", shown(&by)));
            push_instruction(&mut project, Some(i), Basis::Observed);
        } else if i
            .target
            .as_ref()
            .is_some_and(|t| !Path::new(t).starts_with(canonical(&project_root)))
        {
            // Linked out of the repository, or out of the launch folder
            // where there is no repository (12-project-rules; the plain
            // folder seen in `inspect`).
            i.load = Load::Off;
            i.why = Some(
                if scope.repo.is_some() {
                    "linked outside the repository, so not loaded at start"
                } else {
                    "linked outside the launch folder, so not loaded at start"
                }
                .into(),
            );
            push_instruction(&mut project, Some(i), Basis::Inferred);
        } else {
            push_instruction(&mut project, Some(i), Basis::Observed);
        }
    }
    // The project's first, then the user's, each group in its own
    // order. One file under a name in each group is shown once, under
    // the name that loads: the project's while it loads, as a user's
    // `AGENTS.md` linked to a trusted project's is counted, and the
    // user's, in the user's place, while the project waits for trust
    // or the project's name is otherwise off.
    let mut out = project;
    for i in user {
        let real = real_path(&i);
        match out.iter().position(|o| real_path(o) == real) {
            Some(at) if load_rank(i.load) > load_rank(out[at].load) => {
                out.remove(at);
                out.push(i);
            }
            Some(_) => {}
            None => out.push(i),
        }
    }
    // Folders below: read when the agent works there (12-project-rules),
    // and only once the folder is trusted.
    for d in below(dir, 3, 4000) {
        for name in NAMED {
            if let Some(mut i) = instruction(&d.join(name), Origin::Project, Load::Later) {
                i.why = Some(format!(
                    "when it works in {}",
                    d.strip_prefix(dir).unwrap_or(&d).display()
                ));
                if !trust.trusted {
                    i.load = Load::Off;
                    i.why = Some(trust.waits());
                }
                push_instruction(&mut out, Some(i), Basis::Inferred);
            }
        }
    }
    out
}

/// A skill's name as Grok writes it: lower case, and anything that is
/// not an ASCII letter or digit a hyphen (08-skills), a letter
/// outside ASCII included: `päivä` is `p-iv` (seen in `inspect`).
fn skill_name(written: &str) -> String {
    let mut out = String::new();
    for c in written.chars() {
        if c.is_ascii_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_owned()
}

/// The first paragraph of a skill's body, for one with no description
/// in its frontmatter (08-skills).
fn first_paragraph(text: &str) -> String {
    let mut lines = text.lines().peekable();
    if lines.peek().map(|l| l.trim()) == Some("---") {
        lines.next();
        for line in lines.by_ref() {
            if line.trim() == "---" {
                break;
            }
        }
    }
    let mut paragraph: Vec<&str> = vec![];
    for line in lines {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            if paragraph.is_empty() {
                continue;
            }
            break;
        }
        paragraph.push(line);
    }
    paragraph.join(" ")
}

/// The skills under a skills folder, nested folders included. A skill's
/// name is its frontmatter `name` or its folder's, as Grok writes it.
fn scan_skills(folder: &Path, origin: Origin, depth: usize, leave_out: &[&str]) -> Vec<SeenSkill> {
    let mut out = vec![];
    let Ok(entries) = std::fs::read_dir(folder) else {
        return out;
    };
    let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    entries.sort();
    for path in entries {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if name.starts_with('.') || leave_out.contains(&name.as_ref()) {
            continue;
        }
        if path.join("SKILL.md").is_file() {
            if let Some(s) = skill_file(&path.join("SKILL.md"), origin, &name) {
                out.push(s);
            }
        } else if path.is_dir() && depth < 6 {
            out.extend(scan_skills(&path, origin, depth + 1, &[]));
        }
    }
    out
}

fn skill_file(file: &Path, origin: Origin, folder_name: &str) -> Option<SeenSkill> {
    let text = match super::reading::text(file) {
        Ok(text) => text,
        Err(why) => return super::unread_skill(file, origin, folder_name, &why),
    };
    let front = front_matter(&text);
    let description = front
        .get("description")
        .filter(|d| !d.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| first_paragraph(&text));
    // A name with nothing ASCII in it leaves nothing; Grok then uses
    // the folder's name. When neither has an ASCII letter or digit,
    // `inspect` does not list the skill, but a real request carries
    // it, under its folder's name as written: it loads.
    let name = skill_name(
        front
            .get("name")
            .filter(|n| !n.is_empty())
            .map(String::as_str)
            .unwrap_or(folder_name),
    );
    let name = if name.is_empty() {
        let folder = skill_name(folder_name);
        if folder.is_empty() {
            folder_name.to_owned()
        } else {
            folder
        }
    } else {
        name
    };
    let by_paths = front
        .get("paths")
        .is_some_and(|p| !p.is_empty() && p != "[]");
    // A skill with `paths:` in its front matter is not in the
    // first request (seen in a request); it loads later, when
    // the files its paths name are in play. One that is also kept from
    // the model is run by its slash command alone (08-skills).
    let asked = super::asked(&front);
    let (load, why) = match by_paths && !asked {
        true => (
            Load::Later,
            Some("not in the first request; its paths name when it loads".to_owned()),
        ),
        false => super::when(asked),
    };
    Some(SeenSkill {
        name,
        description,
        path: shown(file),
        target: file.parent().and_then(target).map(|p| shown(&p)),
        origin,
        load,
        why,
        ..SeenSkill::default()
    })
}

/// The slash commands in a `commands` folder: each `*.md` directly in it
/// (08-skills).
fn commands_in(folder: &Path, origin: Origin) -> Vec<SeenSkill> {
    rule_instructions(folder, origin, false, &mut vec![])
        .into_iter()
        .filter_map(|command| {
            let path = PathBuf::from(&command.path);
            let stem = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let mut s = skill_file(&path, origin, &stem)?;
            s.why = Some(match s.why {
                Some(w) => format!("a slash command; {w}"),
                None => "a slash command".into(),
            });
            Some(s)
        })
        .collect()
}

fn skills(
    rec: &mut Recorder,
    roots: &Roots,
    home: &Path,
    dir: &Path,
    scope: &Scope,
    trust: &Trust,
    layers: &[Layer],
) -> Vec<SeenSkill> {
    // Priority order (08-skills): the folder, each parent to the root,
    // `[skills] paths` inside the repository, home, the rest of
    // `[skills] paths`, bundled. At each level `.grok`, `.agents`, then
    // the vendor folders while their cells are on.
    let mut all: Vec<SeenSkill> = vec![];
    for vendor in ["claude", "cursor"] {
        compat_note(
            rec,
            roots,
            layers,
            vendor,
            "skills",
            scope
                .project_dirs
                .iter()
                .any(|d| d.join(format!(".{vendor}/skills")).is_dir())
                || roots.home.dir.join(format!(".{vendor}/skills")).is_dir(),
            &format!("{vendor}'s skills"),
        );
    }
    for d in scope.project_dirs.iter().rev() {
        // Starting in home, its folders are the user's own, read below
        // as such; reading them as the project's too would keep the
        // project origin and lose the Cursor leave-out list.
        if canonical(d) == canonical(&roots.home.dir) {
            continue;
        }
        for (folder, on) in [
            (d.join(".grok"), true),
            (d.join(".agents"), true),
            (
                d.join(".claude"),
                compat_on(roots, layers, "claude", "skills"),
            ),
            (
                d.join(".cursor"),
                compat_on(roots, layers, "cursor", "skills"),
            ),
        ] {
            if on {
                all.extend(scan_skills(&folder.join("skills"), Origin::Project, 0, &[]));
                all.extend(commands_in(&folder.join("commands"), Origin::Project));
            }
        }
    }
    let project_root = scope
        .project_dirs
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
            if canonical(&path).starts_with(canonical(&project_root)) != inside {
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
            } else if path.join("SKILL.md").is_file() {
                // A path naming one skill's own folder loads that skill
                // (08-skills; seen in `inspect`).
                let stem = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                if let Some(s) = skill_file(&path.join("SKILL.md"), Origin::User, &stem) {
                    all.push(s);
                }
            } else {
                all.extend(scan_skills(&path, Origin::User, 0, &[]));
            }
        }
    };
    extra(true, &mut all);
    // Home: `$GROK_HOME` itself, then the folders beside it. Grok never
    // lists `shell`, `canvas` or `statusline` from `~/.cursor/skills`
    // (seen in `inspect`).
    all.extend(scan_skills(&home.join("skills"), Origin::User, 0, &[]));
    all.extend(commands_in(&home.join("commands"), Origin::User));
    let user_home = &roots.home.dir;
    for (folder, on, leave_out) in [
        (user_home.join(".agents"), true, &[][..]),
        (
            user_home.join(".claude"),
            compat_on(roots, layers, "claude", "skills"),
            &[][..],
        ),
        (
            user_home.join(".cursor"),
            compat_on(roots, layers, "cursor", "skills"),
            &["shell", "canvas", "statusline"][..],
        ),
    ] {
        if on {
            all.extend(scan_skills(
                &folder.join("skills"),
                Origin::User,
                0,
                leave_out,
            ));
            all.extend(commands_in(&folder.join("commands"), Origin::User));
        }
    }
    extra(false, &mut all);
    all.extend(scan_skills(
        &home.join("bundled/skills"),
        Origin::Plugin,
        0,
        &[],
    ));

    let (disabled, disabled_by) = match decided(layers, &["skills", "disabled"]) {
        Some((v, file)) => (
            strings(&v)
                .iter()
                .map(|n| skill_name(n))
                .collect::<Vec<_>>(),
            Some(file),
        ),
        None => (vec![], None),
    };
    let (ignored, ignored_by_file) = match decided(layers, &["skills", "ignore"]) {
        Some((v, file)) => (
            strings(&v)
                .iter()
                .map(|p| canonical(&expand(roots, p)))
                .collect::<Vec<_>>(),
            Some(file),
        ),
        None => (vec![], None),
    };
    for s in &mut all {
        s.basis = Some(Basis::Inferred);
        if s.origin == Origin::Project && !trust.trusted {
            s.load = Load::Off;
            s.basis = Some(Basis::Observed);
            s.why = Some(trust.waits());
        } else if s.origin == Origin::Project
            && Path::new(&s.path)
                .file_name()
                .is_some_and(|n| n == "SKILL.md")
            && !canonical(Path::new(&s.path)).starts_with(canonical(&project_root))
        {
            // A project skill linked outside the repository, or
            // outside the launch folder where there is none, is not
            // sent, though `inspect` lists it on (seen in a request).
            // Command files linked outside were not checked, so they
            // are left as they were.
            s.load = Load::Off;
            s.basis = Some(Basis::Observed);
            s.why = Some(
                if scope.repo.is_some() {
                    "linked outside the repository, so not sent"
                } else {
                    "linked outside the launch folder, so not sent"
                }
                .into(),
            );
        } else if disabled.contains(&s.name) {
            s.load = Load::Off;
            s.why = Some(format!(
                "disabled in the skills setting in {}",
                disabled_by.as_deref().unwrap_or_default()
            ));
        } else if ignored
            .iter()
            .any(|p| canonical(Path::new(&s.path)).starts_with(p))
        {
            s.load = Load::Off;
            s.why = Some(format!(
                "under a path the skills setting in {} ignores",
                ignored_by_file.as_deref().unwrap_or_default()
            ));
        }
    }
    // The same skill reached twice, as a folder named twice in
    // `[skills] paths` is, is one skill, at the first place that loads:
    // the user's skill linked to the project's own loads through the
    // user's folder while the project waits for trust (seen in
    // `inspect`).
    let loading: BTreeSet<String> = all
        .iter()
        .filter(|s| s.load != Load::Off)
        .map(|s| shown(&canonical(Path::new(&s.path))))
        .collect();
    let mut seen_files: BTreeSet<String> = BTreeSet::new();
    all.retain(|s| {
        let real = shown(&canonical(Path::new(&s.path)));
        (!loading.contains(&real) || s.load != Load::Off) && seen_files.insert(real)
    });
    // A higher-priority skill of the same name wins; one that is off
    // does not shadow the next (08-skills).
    let mut seen: Vec<(String, String)> = vec![];
    for s in &mut all {
        if s.load == Load::Off {
            continue;
        }
        if let Some((_, first)) = seen.iter().find(|(n, _)| *n == s.name) {
            s.load = Load::Off;
            s.why = Some(format!("shadowed by {first}"));
        } else {
            seen.push((s.name.clone(), s.path.clone()));
        }
    }
    all
}

/// A hook and where it sits, for the rules that treat one file's hooks
/// apart from another's.
struct PendingHook {
    hook: Hook,
    project: bool,
    /// From a file under `/etc/grok`, which the managed-only pin
    /// exempts (10-hooks).
    etc: bool,
    /// From an unsigned `$GROK_HOME/requirements.toml`: the user's own
    /// for trust, and a signature on it cannot be checked here
    /// (10-hooks).
    home_requirements: bool,
    /// From Claude's `settings.json`, which the import marker switches
    /// off (see the module note).
    imported: bool,
}

/// How Cursor's flat entries in one file stand: they run only from
/// `~/.cursor/hooks.json`, the project root's `.cursor/hooks.json` and
/// the administrator's, and only while their switch is on (10-hooks).
enum Flat {
    Runs,
    /// The switch is off; what decided it.
    SwitchedOff(String),
    /// This file's flat entries are not read.
    WrongFile,
}

/// The hooks in one value: matcher groups, and Cursor's flat entries
/// straight under the event.
fn hooks_value(file: &str, origin: Origin, v: &Value, flat: &Flat) -> Vec<Hook> {
    let mut out = super::claude::hooks_in(file, origin, v, true);
    if let Some(events) = v["hooks"].as_object() {
        for (event, entries) in events {
            for (i, h) in entries.as_array().into_iter().flatten().enumerate() {
                if h.get("hooks").is_none() && h["command"].is_string() {
                    let (on, note) = match flat {
                        Flat::Runs => (true, None),
                        Flat::SwitchedOff(by) => (
                            false,
                            Some(format!(
                                "a Cursor entry, which runs only while cursor_hook_entries is on; it is off by {by}"
                            )),
                        ),
                        Flat::WrongFile => (
                            false,
                            Some(
                                "a Cursor entry, which Grok reads only from the user's, the project root's and the administrator's hooks file"
                                    .into(),
                            ),
                        ),
                    };
                    out.push(Hook {
                        event: event.clone(),
                        matcher: None,
                        kind: h["type"].as_str().unwrap_or("command").to_owned(),
                        run: h["command"].as_str().unwrap_or_default().to_owned(),
                        timeout: h["timeout"].as_u64(),
                        status: None,
                        file: file.to_owned(),
                        origin,
                        on,
                        note,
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

/// The hooks in a JSON file. A blank file is no error (10-hooks).
fn hooks_json(
    rec: &mut Recorder,
    file: &Path,
    origin: Origin,
    flat: &Flat,
    seen: &mut BTreeSet<String>,
) -> Vec<Hook> {
    if !seen.insert(shown(&canonical(file))) {
        return vec![];
    }
    let Some(text) = rec.text(file, origin, true) else {
        return vec![];
    };
    if text.trim().is_empty() {
        return vec![];
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(v) => hooks_value(&shown(file), origin, &v, flat),
        Err(e) => {
            rec.notes.push(super::unread(file, &format!("JSON: {e}")));
            vec![]
        }
    }
}

fn hooks_in_folder(
    rec: &mut Recorder,
    folder: &Path,
    origin: Origin,
    seen: &mut BTreeSet<String>,
) -> Vec<Hook> {
    let mut out = vec![];
    if let Ok(entries) = std::fs::read_dir(folder) {
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        for f in files {
            out.extend(hooks_json(rec, &f, origin, &Flat::WrongFile, seen));
        }
    }
    out
}

fn pending(
    hooks: Vec<Hook>,
    project: bool,
    etc: bool,
    home_requirements: bool,
) -> Vec<PendingHook> {
    hooks
        .into_iter()
        .map(|hook| PendingHook {
            hook,
            project,
            etc,
            home_requirements,
            imported: false,
        })
        .collect()
}

/// The same hooks, marked as Claude's own for the import marker.
fn imported_hooks(mut hooks: Vec<PendingHook>, imported: bool) -> Vec<PendingHook> {
    for p in &mut hooks {
        p.imported = imported;
    }
    hooks
}

/// Grok's event for a name as written, when it knows it: its own names,
/// Cursor's camelCase names, the snake_case names and `SubagentEnd`
/// (10-hooks). `None` is a name Grok skips.
fn grok_event(written: &str) -> Option<&'static str> {
    // Cursor's names that are no spelling of a Grok event, in Cursor's
    // own spelling only.
    let alias = match written {
        "SubagentEnd" | "subagentEnd" | "subagent_end" => Some("SubagentStop"),
        "beforeShellExecution" | "beforeMCPExecution" | "beforeReadFile" => Some("PreToolUse"),
        "afterShellExecution" | "afterMCPExecution" | "afterFileEdit" | "afterAgentThought" => {
            Some("PostToolUse")
        }
        "afterAgentResponse" => Some("Stop"),
        "beforeSubmitPrompt" => Some("UserPromptSubmit"),
        _ => None,
    };
    alias.or_else(|| {
        events("grok").iter().copied().find(|known| {
            let mut snake = String::new();
            for c in known.chars() {
                if c.is_ascii_uppercase() && !snake.is_empty() {
                    snake.push('_');
                }
                snake.push(c.to_ascii_lowercase());
            }
            let camel = known[..1].to_ascii_lowercase() + &known[1..];
            written == *known || written == camel || written == snake
        })
    })
}

/// A project hook source linked outside the repository, or outside
/// the launch folder where there is none, or a link that leads
/// nowhere: a real run then runs no hook at all, not that file's, not
/// the project's others, not the user's, and stderr says "Hooks
/// loaded with 1 error", while `inspect` lists them all without an
/// error (seen in requests). The sources are a `*.json` in
/// `.grok/hooks`, the folder `.grok/hooks`, `.claude/settings.json`,
/// `.claude/settings.local.json`, `.cursor/hooks.json`, and `.claude`,
/// `.cursor` or `.grok` itself as a link, even with no settings file
/// in it. It
/// holds when the linked file has no hooks, when the vendor's hooks
/// are switched off in `[compat]`, and in an untrusted folder, so the
/// check pays no attention to either. It does not hold for a link
/// inside the repository, for the user's own files linked anywhere,
/// for a linked file in `.grok/hooks` that is no `.json`, for
/// `.claude/skills` as a link, or for a file that is not JSON, where
/// only that file is left out.
fn hook_poison(scope: &Scope) -> Option<PathBuf> {
    if scope.no_project_hooks {
        return None;
    }
    let boundary = canonical(
        scope
            .project_dirs
            .first()
            .map(PathBuf::as_path)
            .unwrap_or(Path::new("/")),
    );
    let dangling = |p: &Path| {
        std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink()) && !p.exists()
    };
    let outside = |p: &Path| p.exists() && !canonical(p).starts_with(&boundary);
    // A folder source counts as written, whatever is in it; a file
    // source only when it is JSON, a blank file included, as a blank
    // hook file is no error (10-hooks).
    let folder_source = |p: &Path| dangling(p) || outside(p);
    let file_source = |p: &Path| {
        dangling(p)
            || (outside(p)
                && super::reading::text(p).is_ok_and(|text| {
                    text.trim().is_empty() || serde_json::from_str::<Value>(&text).is_ok()
                }))
    };
    for d in &scope.project_dirs {
        for name in [".grok", ".claude", ".cursor", ".grok/hooks"] {
            let folder = d.join(name);
            if folder_source(&folder) {
                return Some(folder);
            }
        }
        let mut files = vec![
            d.join(".claude/settings.json"),
            d.join(".claude/settings.local.json"),
            d.join(".cursor/hooks.json"),
        ];
        if let Ok(entries) = std::fs::read_dir(d.join(".grok/hooks")) {
            let mut json: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().is_some_and(|x| x == "json"))
                .collect();
            json.sort();
            files.extend(json);
        }
        for file in files {
            if file_source(&file) {
                return Some(file);
            }
        }
    }
    None
}

fn hooks(
    rec: &mut Recorder,
    roots: &Roots,
    home: &Path,
    scope: &Scope,
    trust: &Trust,
    layers: &[Layer],
) -> Vec<Hook> {
    // Cursor's flat entries run only while their switch is on, off by
    // default (10-hooks).
    let flat_switch = match roots.env.get("GROK_CURSOR_HOOK_ENTRIES") {
        Some(v) => (
            matches!(v.as_str(), "1" | "true" | "yes" | "on"),
            "GROK_CURSOR_HOOK_ENTRIES".to_owned(),
        ),
        None => match decided(layers, &["features", "cursor_hook_entries"]) {
            Some((v, file)) => (v == Value::Bool(true), file),
            None => (false, "the default".to_owned()),
        },
    };
    let flat_for = |allowed: bool| {
        if !allowed {
            Flat::WrongFile
        } else if flat_switch.0 {
            Flat::Runs
        } else {
            Flat::SwitchedOff(flat_switch.1.clone())
        }
    };

    let imported = claude_imported(layers);
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut all: Vec<PendingHook> = vec![];
    // The user's own: `$GROK_HOME/hooks/*.json`, the folders
    // `$GROK_HOME/hooks-paths` names, the config layers'
    // `[[hooks.<Event>]]`, and the vendor files while their cells are
    // on (10-hooks).
    all.extend(pending(
        hooks_in_folder(rec, &home.join("hooks"), Origin::User, &mut seen),
        false,
        false,
        false,
    ));
    let hooks_paths = home.join("hooks-paths");
    if let Some(text) = rec.text(&hooks_paths, Origin::User, true) {
        let named: Vec<String> = match serde_json::from_str::<Value>(&text) {
            Ok(v) if v.is_array() => strings(&v),
            _ => text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#'))
                .map(str::to_owned)
                .collect(),
        };
        for written in named {
            let folder = expand(roots, &written);
            let folder = if folder.is_absolute() {
                folder
            } else {
                home.join(&folder)
            };
            if folder.is_dir() {
                all.extend(pending(
                    hooks_in_folder(rec, &folder, Origin::User, &mut seen),
                    false,
                    false,
                    false,
                ));
            } else if folder.is_file() {
                // A path may name one hook file, as `/hooks-add` accepts
                // (10-hooks).
                all.extend(pending(
                    hooks_json(rec, &folder, Origin::User, &Flat::WrongFile, &mut seen),
                    false,
                    false,
                    false,
                ));
            } else {
                rec.notes.push(format!(
                    "{} names {}, which is not there; its hooks are not shown",
                    shown(&hooks_paths),
                    shown(&folder)
                ));
            }
        }
    }
    for layer in layers.iter().filter(|l| !l.project) {
        if layer.value["hooks"].is_object()
            && seen.insert(shown(&canonical(Path::new(&layer.file.path))))
        {
            // An unsigned requirements file in `$GROK_HOME` waits for
            // folder trust as the user's own (10-hooks).
            let home_requirements = layer.requirements && !layer.etc;
            let origin = if home_requirements {
                Origin::User
            } else {
                layer.file.origin
            };
            rec.record(Path::new(&layer.file.path), origin, true, false);
            all.extend(pending(
                hooks_value(&layer.file.path, origin, &layer.value, &Flat::WrongFile),
                false,
                layer.etc,
                home_requirements,
            ));
        }
    }
    let user_home = &roots.home.dir;
    for vendor in ["claude", "cursor"] {
        compat_note(
            rec,
            roots,
            layers,
            vendor,
            "hooks",
            user_home.join(format!(".{vendor}")).is_dir()
                || scope
                    .project_dirs
                    .iter()
                    .any(|d| d.join(format!(".{vendor}")).is_dir()),
            &format!("{vendor}'s hooks"),
        );
    }
    if compat_on(roots, layers, "claude", "hooks") {
        for name in ["settings.json", "settings.local.json"] {
            all.extend(imported_hooks(
                pending(
                    hooks_json(
                        rec,
                        &user_home.join(".claude").join(name),
                        Origin::User,
                        &Flat::WrongFile,
                        &mut seen,
                    ),
                    false,
                    false,
                    false,
                ),
                imported.is_some(),
            ));
        }
    }
    if compat_on(roots, layers, "cursor", "hooks") {
        all.extend(pending(
            hooks_json(
                rec,
                &user_home.join(".cursor/hooks.json"),
                Origin::User,
                &flat_for(true),
                &mut seen,
            ),
            false,
            false,
            false,
        ));
    }
    // The administrator's Cursor file, when there is one.
    let etc_cursor = roots.etc.join("grok/hooks.json");
    if etc_cursor.is_file() {
        all.extend(pending(
            hooks_json(
                rec,
                &etc_cursor,
                Origin::Managed,
                &flat_for(true),
                &mut seen,
            ),
            false,
            true,
            false,
        ));
    }
    // The project's, root down to the folder. Starting in home, `/` or
    // the temporary folder reads none of them (10-hooks).
    if !scope.no_project_hooks {
        for (i, d) in scope.project_dirs.iter().enumerate() {
            all.extend(pending(
                hooks_in_folder(rec, &d.join(".grok/hooks"), Origin::Project, &mut seen),
                true,
                false,
                false,
            ));
            if compat_on(roots, layers, "claude", "hooks") {
                for name in ["settings.json", "settings.local.json"] {
                    all.extend(imported_hooks(
                        pending(
                            hooks_json(
                                rec,
                                &d.join(".claude").join(name),
                                Origin::Project,
                                &Flat::WrongFile,
                                &mut seen,
                            ),
                            true,
                            false,
                            false,
                        ),
                        imported.is_some(),
                    ));
                }
            }
            if compat_on(roots, layers, "cursor", "hooks") {
                all.extend(pending(
                    hooks_json(
                        rec,
                        &d.join(".cursor/hooks.json"),
                        Origin::Project,
                        &flat_for(i == 0),
                        &mut seen,
                    ),
                    true,
                    false,
                    false,
                ));
            }
        }
    }

    let known = events("grok");
    let mut out: Vec<Hook> = vec![];
    let mut etc_flags: Vec<bool> = vec![];
    for p in all {
        let mut h = p.hook;
        h.basis = Some(Basis::Inferred);
        // The event as Grok reads it; the name as written stays in its
        // place in the file.
        let event = grok_event(&h.event);
        if let Some(event) = event {
            h.event = event.to_owned();
        }
        if p.imported {
            h.on = false;
            h.modes = vec![];
            h.basis = Some(Basis::Observed);
            h.note = Some(format!(
                "claude_compat.imported is true in {}, so Grok does not read Claude's hooks from this file",
                imported.as_deref().unwrap_or_default()
            ));
        } else if p.project && !trust.trusted {
            h.on = false;
            h.basis = Some(Basis::Observed);
            h.note = Some(trust.waits());
        } else if !p.project && h.origin != Origin::Managed && !trust.trusted && h.on {
            // Headless counts the folder as trusted for the user's own
            // hooks; interactive waits (10-hooks).
            h.on = false;
            h.modes = vec![Mode::Interactive];
            h.note = Some(format!(
                "waits for folder trust interactively, as no grant is in {}{HEADLESS}",
                shown(&trust.store)
            ));
        }
        if event.is_none() {
            // Grok skips an event name it does not know (10-hooks).
            h.on = false;
            h.modes = vec![];
            h.note = Some(format!("Grok does not know the event {}", h.event));
        }
        if p.home_requirements {
            let signature = format!("a signature on {} cannot be checked here", h.file);
            h.note = Some(match h.note {
                Some(n) => format!("{n}; {signature}"),
                None => signature,
            });
        }
        etc_flags.push(p.etc);
        out.push(h);
    }

    // The managed-only pin skips every hook outside the administrator's
    // files, `$GROK_HOME`'s managed files included. Any value but
    // `false` engages it, and Claude's managed settings can set it too
    // (10-hooks).
    let mut pin: Option<String> = None;
    for layer in layers.iter().filter(|l| !l.project) {
        for key in ["allow_managed_hooks_only", "allowManagedHooksOnly"] {
            let v = &layer.value[key];
            if !v.is_null() && v != &Value::Bool(false) {
                pin = Some(layer.file.path.clone());
            }
        }
    }
    let claude_managed = roots.claude_managed.join("managed-settings.json");
    if let Some(v) = rec.json(&claude_managed, Origin::Managed, false) {
        let pin_value = &v["allowManagedHooksOnly"];
        if !pin_value.is_null() && pin_value != &Value::Bool(false) {
            pin = Some(shown(&claude_managed));
        }
    }
    if let Some(by) = pin {
        for (h, etc) in out.iter_mut().zip(&etc_flags) {
            if !etc && known.contains(&h.event.as_str()) {
                h.on = false;
                h.modes = vec![];
                let pin_note = format!(
                    "hooks outside managed policy are disabled by the allow_managed_hooks_only pin in {by}"
                );
                // In place of the words that a headless run runs it.
                h.note = Some(match h.note.take() {
                    Some(n) if !n.ends_with(HEADLESS) => format!("{n}; {pin_note}"),
                    _ => pin_note,
                });
            }
        }
    }
    // One project hook source linked outside stops every hook, the
    // user's and the administrator's included, whatever else says
    // (see [`hook_poison`]).
    if let Some(source) = hook_poison(scope) {
        let why = format!(
            "Grok runs no hook at all: {} is a project hook source linked outside {}",
            shown(&source),
            if scope.repo.is_some() {
                "the repository"
            } else {
                "the launch folder"
            }
        );
        rec.notes.push(format!(
            "{why}, or a link that leads nowhere; a real run reports \"Hooks loaded with 1 error\" and `inspect` lists them without an error"
        ));
        for h in &mut out {
            h.on = false;
            h.modes = vec![];
            h.basis = Some(Basis::Observed);
            // In place of any other reason: one of them says that a
            // headless run runs the hook.
            h.note = Some(why.clone());
        }
    }
    out
}

/// Every setting each layer makes, but hooks and servers (shown as
/// those), opened down to their values. A later layer's value wins; a
/// later list replaces an earlier one, except permission rules, which
/// are joined. A project's layer loads only some sections, and some of
/// those only in a trusted folder (05-configuration).
fn settings(
    rec: &mut Recorder,
    roots: &Roots,
    scope: &Scope,
    trust: &Trust,
    layers: &[Layer],
) -> Vec<Setting> {
    const PROJECT_LOADS: &[&str] = &["mcp_servers", "plugins", "env", "permission", "mcp"];
    let mut out: Vec<Setting> = vec![];
    for layer in layers {
        for (key, value) in leaves(&layer.value) {
            let top = key.split('.').next().unwrap_or_default();
            if key.is_empty() || top == "hooks" || top == "mcp_servers" {
                continue;
            }
            let why = if layer.requirements
                && key == "folder_trust.enabled"
                && value == Value::Bool(false)
            {
                // It does nothing there; trust stays on (10-hooks).
                Some("a requirements file cannot switch folder trust off".into())
            } else if layer.project && !PROJECT_LOADS.contains(&top) {
                Some(
                    "a project config loads only its mcp_servers, plugins, env, permission and mcp sections"
                        .into(),
                )
            } else if layer.project
                && !trust.trusted
                && matches!(top, "env" | "permission" | "mcp" | "plugins")
            {
                Some(trust.waits())
            } else {
                None
            };
            out.push(Setting {
                key,
                value,
                file: layer.file.path.clone(),
                origin: layer.file.origin,
                overridden: false,
                why,
                basis: Some(Basis::Inferred),
                ..Setting::default()
            });
        }
    }
    // Claude's permission rules reach Grok, the user's and the
    // project's, `settings.local.json` included
    // (22-permissions-and-safety). After a Claude import both file
    // names count alike: only `deny` and `ask` apply.
    let imported = claude_imported(layers);
    let mut unread = vec![roots.claude_managed.join("managed-settings.json")];
    if let Some(root) = &scope.repo {
        let main = main_root(root);
        if main != *root {
            unread.push(main.join(".claude/settings.local.json"));
        }
    }
    for file in unread.iter().filter(|file| file.is_file()) {
        rec.notes.push(format!(
            "Grok also follows permission rules in {}; they are not shown here",
            shown(file)
        ));
    }
    let mut permission_files: Vec<(PathBuf, Origin, bool)> = vec![
        (
            roots.home.dir.join(".claude/settings.json"),
            Origin::User,
            false,
        ),
        (
            roots.home.dir.join(".claude/settings.local.json"),
            Origin::User,
            false,
        ),
    ];
    for d in &scope.project_dirs {
        permission_files.push((d.join(".claude/settings.json"), Origin::Project, true));
        permission_files.push((d.join(".claude/settings.local.json"), Origin::Local, true));
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (file, origin, project) in permission_files {
        if !seen.insert(shown(&canonical(&file))) {
            continue;
        }
        let Some(v) = rec.json(&file, origin, true) else {
            continue;
        };
        for (key, value) in leaves(&v["permissions"]) {
            if key.is_empty() {
                continue;
            }
            // The import marker drops Claude's `allow` rules and
            // `defaultMode`, in `settings.local.json` as in
            // `settings.json`; `deny` and `ask` still hold.
            let dropped = imported.is_some() && matches!(key.as_str(), "allow" | "defaultMode");
            out.push(Setting {
                key: format!("permissions.{key}"),
                value,
                file: shown(&file),
                origin,
                overridden: false,
                why: if dropped {
                    Some(format!(
                        "claude_compat.imported is true in {}, so this Claude permission setting is not read",
                        imported.as_deref().unwrap_or_default()
                    ))
                } else if project && !trust.trusted {
                    Some(trust.waits())
                } else {
                    None
                },
                basis: Some(if dropped {
                    Basis::Observed
                } else {
                    Basis::Inferred
                }),
                ..Setting::default()
            });
        }
    }
    // Only the rule lists are joined; a scalar permission setting is
    // overridden like any other (22-permissions-and-safety).
    let joined = |s: &Setting| {
        s.value.is_array()
            && matches!(
                s.key.rsplit('.').next(),
                Some("allow" | "deny" | "ask" | "rules")
            )
            && (s.key.starts_with("permission.") || s.key.starts_with("permissions."))
    };
    let n = out.len();
    for i in 0..n {
        if out[i].why.is_some() || joined(&out[i]) {
            continue;
        }
        out[i].overridden = out[i + 1..]
            .iter()
            .any(|s| s.key == out[i].key && s.why.is_none());
    }
    out
}

fn servers(
    rec: &mut Recorder,
    roots: &Roots,
    dir: &Path,
    scope: &Scope,
    trust: &Trust,
    layers: &[Layer],
) -> Vec<Server> {
    // In priority order, highest first (07-mcp-servers): requirements
    // files, the project config chain deepest first, the user's and
    // managed config, Claude's, Cursor's, then `.mcp.json`. A project's
    // server waits for folder trust; `inspect` lists it anyway. Which
    // entry wins a name is settled first, in the same order as in a
    // trusted folder, and only then are the project's dropped, so an
    // untrusted project's `.grok/config.toml` or `.cursor/mcp.json`
    // entry keeps the user's of the same name from starting too; the
    // project's `.mcp.json` ranks below the user's files, so there the
    // user's starts (seen in requests, not in `inspect`).
    let (disabled, disabled_by) = match decided(layers, &["disabled_mcp_servers"]) {
        Some((v, file)) => (strings(&v), Some(file)),
        None => (vec![], None),
    };
    let imported = claude_imported(layers);
    let imported_why = imported.as_ref().map(|file| {
        format!(
            "claude_compat.imported is true in {file}, so Grok does not read this Claude server"
        )
    });
    struct Pending {
        server: Server,
        /// Off for a reason that does not win its name: the import
        /// marker leaves it unread, or it is in the project's
        /// `.mcp.json`, which ranks below the user's files. One that
        /// waits for trust in the project's `.grok/config.toml` or
        /// `.cursor/mcp.json` still wins its name first.
        passes: bool,
        enabled_off: bool,
    }
    let mut out: Vec<Pending> = vec![];
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut add = |name: &str,
                   v: &Value,
                   file: &Path,
                   origin: Origin,
                   passes: Option<String>,
                   wins_name: bool,
                   basis: Basis,
                   out: &mut Vec<Pending>| {
        if !seen.insert(format!("{}:{origin:?}:{name}", shown(&canonical(file)))) {
            return;
        }
        let enabled_off = v["enabled"] == Value::Bool(false);
        let passes_name = passes.is_some();
        out.push(Pending {
            server: Server {
                name: name.to_owned(),
                run: super::claude::server_run(v),
                file: shown(file),
                origin,
                on: !enabled_off && !passes_name,
                why: match passes {
                    Some(why) => Some(why),
                    None if enabled_off => Some("enabled is false".into()),
                    None => None,
                },
                basis: Some(basis),
                ..Server::default()
            },
            passes: passes_name && !wins_name,
            enabled_off,
        });
    };
    for layer in layers.iter().rev().filter(|l| l.requirements) {
        for (name, v) in layer.value["mcp_servers"].as_object().into_iter().flatten() {
            add(
                name,
                v,
                Path::new(&layer.file.path),
                layer.file.origin,
                None,
                true,
                Basis::Inferred,
                &mut out,
            );
        }
    }
    for layer in layers.iter().rev().filter(|l| l.project) {
        for (name, v) in layer.value["mcp_servers"].as_object().into_iter().flatten() {
            add(
                name,
                v,
                Path::new(&layer.file.path),
                Origin::Project,
                (!trust.trusted).then(|| trust.waits()),
                true,
                if trust.trusted {
                    Basis::Inferred
                } else {
                    Basis::Observed
                },
                &mut out,
            );
        }
    }
    for layer in layers
        .iter()
        .rev()
        .filter(|l| !l.project && !l.requirements)
    {
        for (name, v) in layer.value["mcp_servers"].as_object().into_iter().flatten() {
            add(
                name,
                v,
                Path::new(&layer.file.path),
                layer.file.origin,
                None,
                true,
                Basis::Inferred,
                &mut out,
            );
        }
    }
    let user_home = &roots.home.dir;
    compat_note(
        rec,
        roots,
        layers,
        "claude",
        "mcps",
        user_home.join(".claude.json").is_file(),
        "Claude's MCP servers",
    );
    compat_note(
        rec,
        roots,
        layers,
        "cursor",
        "mcps",
        user_home.join(".cursor/mcp.json").is_file() || dir.join(".cursor/mcp.json").is_file(),
        "Cursor's MCP servers",
    );
    if compat_on(roots, layers, "claude", "mcps") {
        let file = user_home.join(".claude.json");
        if let Some(v) = rec.json(&file, Origin::User, false) {
            let basis = if imported.is_some() {
                Basis::Observed
            } else {
                Basis::Inferred
            };
            // The launch folder's own entry, exactly that folder and no
            // parent of it, before the top level (seen in `inspect`).
            for key in [shown(&canonical(dir)), shown(dir)] {
                for (name, s) in v["projects"][&key]["mcpServers"]
                    .as_object()
                    .into_iter()
                    .flatten()
                {
                    add(
                        name,
                        s,
                        &file,
                        Origin::Local,
                        imported_why.clone(),
                        imported.is_none(),
                        basis,
                        &mut out,
                    );
                }
            }
            for (name, s) in v["mcpServers"].as_object().into_iter().flatten() {
                add(
                    name,
                    s,
                    &file,
                    Origin::User,
                    imported_why.clone(),
                    imported.is_none(),
                    basis,
                    &mut out,
                );
            }
        }
    }
    if compat_on(roots, layers, "cursor", "mcps") {
        // Cursor's file may hold comments and trailing commas, and
        // Grok accepts them (07-mcp-servers).
        // The project's file is the launch folder's alone (seen in
        // `inspect` from a subfolder); in home it is the user's file.
        let mut cursor_files = vec![];
        if canonical(dir) != canonical(user_home) {
            cursor_files.push((
                dir.join(".cursor/mcp.json"),
                Origin::Project,
                (!trust.trusted).then(|| trust.waits()),
            ));
        }
        cursor_files.push((user_home.join(".cursor/mcp.json"), Origin::User, None));
        for (file, origin, passes) in cursor_files {
            if let Some(v) = rec.jsonc(&file, origin, false) {
                for (name, s) in v["mcpServers"].as_object().into_iter().flatten() {
                    add(
                        name,
                        s,
                        &file,
                        origin,
                        passes.clone(),
                        true,
                        if passes.is_some() {
                            Basis::Observed
                        } else {
                            Basis::Inferred
                        },
                        &mut out,
                    );
                }
            }
        }
    }
    for d in scope.project_dirs.iter().rev() {
        let file = d.join(".mcp.json");
        if let Some(v) = rec.json(&file, Origin::Project, false) {
            for (name, s) in v["mcpServers"].as_object().into_iter().flatten() {
                add(
                    name,
                    s,
                    &file,
                    Origin::Project,
                    imported_why
                        .clone()
                        .or_else(|| (!trust.trusted).then(|| trust.waits())),
                    imported.is_none() && trust.trusted,
                    if imported.is_some() {
                        Basis::Observed
                    } else {
                        Basis::Inferred
                    },
                    &mut out,
                );
            }
        }
    }
    // The first entry of a name that loads, is switched off in its own
    // file, or waits for trust in the project's `.grok/config.toml`
    // or `.cursor/mcp.json` wins its name, `enabled = false` included:
    // a project's switched-off server replaces the user's, trusted or
    // not, and a requirements entry keeps the project's off. The name
    // is settled before the untrusted project's entries are dropped,
    // so neither of the pair starts. One that the import marker
    // leaves unread, or that waits for trust in the project's
    // `.mcp.json`, does not shadow the user's. The disabled list
    // switches a name off wherever it is set (07-mcp-servers).
    let mut winners: Vec<(String, String, Option<String>)> = vec![];
    for p in &mut out {
        if disabled.contains(&p.server.name) {
            p.server.on = false;
            p.server.why = Some(format!(
                "named in disabled_mcp_servers in {}",
                disabled_by.as_deref().unwrap_or_default()
            ));
            continue;
        }
        if p.passes {
            continue;
        }
        if let Some((_, winner, winner_why)) = winners.iter().find(|(n, _, _)| *n == p.server.name)
        {
            p.server.on = false;
            p.server.why = Some(match winner_why {
                Some(why) if why.contains("waits for folder trust") => {
                    p.server.basis = Some(Basis::Observed);
                    format!(
                        "a server of the same name in {winner} wins its name first, and that one {why}, so neither starts"
                    )
                }
                _ => format!("a server of the same name in {winner} wins"),
            });
        } else {
            winners.push((
                p.server.name.clone(),
                p.server.file.clone(),
                p.server.why.clone(),
            ));
            if p.enabled_off {
                p.server.on = false;
            }
        }
    }
    out.into_iter().map(|p| p.server).collect()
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
            why: Some(
                "the models default; a --model flag or a pick in the session can change it".into(),
            ),
            modes: vec![],
        }),
        None => out.push(Fact {
            about: "model".into(),
            value: None,
            basis: Basis::Unknown,
            from: shown(&home.join("config.toml")),
            why: Some(
                "no models default is set, and the built-in or remote default is in no file here"
                    .into(),
            ),
            modes: vec![],
        }),
    }
    // The profile: `GROK_AGENT`, then `[agent] definition`, then
    // `[agent] name` (05-configuration).
    if let Some(agent) = roots.env.get("GROK_AGENT") {
        out.push(Fact {
            about: "profile".into(),
            value: Some(agent.clone()),
            basis: Basis::Inferred,
            from: "GROK_AGENT".into(),
            why: Some("the agent GROK_AGENT names; a terminal has its own environment".into()),
            modes: vec![],
        });
    } else if let Some((v, from)) =
        decided(layers, &["agent", "definition"]).or_else(|| decided(layers, &["agent", "name"]))
    {
        out.push(Fact {
            about: "profile".into(),
            value: v.as_str().map(str::to_owned),
            basis: Basis::Inferred,
            from,
            why: Some("the agent definition or name in the config".into()),
            modes: vec![],
        });
    }
    if roots.env.contains_key("GROK_CONFIG") || roots.env.contains_key("GROK_CONFIG_PATH") {
        out.push(Fact {
            about: "override".into(),
            value: Some("a config layer is set".into()),
            basis: Basis::Unknown,
            from: if roots.env.contains_key("GROK_CONFIG") {
                "GROK_CONFIG".into()
            } else {
                "GROK_CONFIG_PATH".into()
            },
            why: Some(
                "that layer's soft settings are not read here, and a terminal has its own environment"
                    .into(),
            ),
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
        why: Some(
            "the relay (agent stdio and daemon) route was not observed; interactive and headless differ on the user's own hooks in an untrusted folder"
                .into(),
        ),
        modes: vec![Mode::Relay],
    });
    out
}
