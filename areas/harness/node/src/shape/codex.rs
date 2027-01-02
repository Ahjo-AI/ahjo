//! What Codex reads, from its source at `rust-v0.169.0` (the installed
//! release; `codex-rs/core/src/harness_md.rs`, `config/src/loader`,
//! `ext/skills/src/loader`, `hooks/src/engine/discovery.rs`).
//!
//! Instructions: `~/.codex/AGENTS.override.md`, or `AGENTS.md` when the
//! override is missing or blank; then, from the project root (the nearest
//! folder up holding a `project_root_markers` entry, `.git` by default) down
//! to the folder, one file per folder: `AGENTS.override.md`, `AGENTS.md` or
//! the first of `project_doc_fallback_filenames`. Project files share
//! `project_doc_max_bytes` (32 KiB): the one that crosses it is cut, later
//! ones are left out. A project marked `untrusted` gets none. With
//! `features.memories` on, `memories/memory_summary.md` (about 2,500
//! tokens of it).
//!
//! Configuration: `/etc/codex/config.toml`, `~/.codex/config.toml`, then
//! each `.codex/config.toml` from the project root down, only where the
//! project is trusted; later wins. Hooks come from `hooks.json` beside each
//! of those and from their `[hooks]`; `[hooks.state]` in the user's file
//! switches one off and holds the hash it was trusted at.
//!
//! Skills: every `SKILL.md` in the folders below, unless it is itself a link
//! or its front matter gives Codex no description. This, and that a project's
//! `hooks.json` needs no `config.toml` beside it, was seen in 0.179.0, by its
//! app server's `skills/list` and `hooks/list` in a made-up home. A skill whose
//! `agents/openai.yaml` sets `policy.allow_implicit_invocation` to false is
//! not in the prompt, and `$name` loads it (Codex's own skill-creator says so,
//! and a request to a stand-in server showed it).

use super::front::{LONG, Of, Unread, codex_waits, front};
use super::{Roots, ancestors, edit, instruction, odd, shown, source, toml_file};
use ahjo_core::Error;
use ahjo_harness_contract::commands::HookEdited;
use ahjo_harness_contract::shape::{
    Basis, Hook, HookChange, HookEdit, INVALID, Instruction, Load, Origin, STALE, SeenSkill,
    Server, Setting, Shape, Source,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const DOC_BUDGET: u64 = 32 * 1024;
const SCAN_DEPTH: usize = 6;
/// The characters a skill's name may have.
const LONGEST_NAME: usize = 64;
const DEFAULT_TIMEOUT: u64 = 600;
/// What it reads of its memories, about 2,500 tokens.
const MEMORY_BYTES: u64 = 10_000;
const DEFAULT_CONTEXT_LIMIT: u64 = 2500;

fn codex_home(roots: &Roots) -> PathBuf {
    roots.home.dir.join(".codex")
}

/// A configuration layer: its file, where it comes from, its value, and
/// whether Codex uses it (an untrusted project's is read but not used).
struct Layer {
    file: Source,
    value: Value,
    on: bool,
}

/// The value of `key` that wins among the layers in use, and the file that
/// sets it.
fn decided(layers: &[Layer], key: &[&str]) -> Option<(Value, String)> {
    let set = |l: &Layer| {
        let v = key.iter().fold(&l.value, |v, k| &v[*k]);
        (!v.is_null()).then(|| (v.clone(), l.file.path.clone()))
    };
    layers.iter().rev().filter(|l| l.on).find_map(set)
}

/// The project root: the nearest folder at or above `dir` with a marker.
/// A `.git` folder counts only with a `HEAD` in it.
fn project_root(dir: &Path, markers: &[String]) -> Option<PathBuf> {
    dir.ancestors()
        .find(|d| {
            markers.iter().any(|m| {
                let p = d.join(m);
                if m == ".git" && p.is_dir() {
                    p.join("HEAD").exists()
                } else {
                    p.exists()
                }
            })
        })
        .map(Path::to_owned)
}

fn strings(v: &Value) -> Option<Vec<String>> {
    v.as_array().map(|a| {
        a.iter()
            .filter_map(|x| x.as_str().map(str::to_owned))
            .collect()
    })
}

/// The trust the user gave the folder, its project root or the main
/// repository: which of them, and `trusted` or `untrusted`.
fn trust(user: &Value, keys: &[&Path]) -> Option<(String, String)> {
    keys.iter().find_map(|k| {
        let canon = k.canonicalize().unwrap_or_else(|_| k.to_path_buf());
        [shown(&canon), shown(k)].into_iter().find_map(|key| {
            let level = user["projects"][&key]["trust_level"].as_str()?.to_owned();
            Some((key, level))
        })
    })
}

pub fn read(roots: &Roots, dir: &Path) -> Shape {
    let mut shape = Shape::default();
    let home = codex_home(roots);
    let mut notes = vec![];
    let system_file = roots.codex_system.join("config.toml");
    let user_file = home.join("config.toml");
    let system = toml_file(&system_file, &mut notes);
    let user = toml_file(&user_file, &mut notes).unwrap_or(json!({}));
    let markers = strings(&user["project_root_markers"])
        .or_else(|| {
            system
                .as_ref()
                .and_then(|s| strings(&s["project_root_markers"]))
        })
        .unwrap_or_else(|| vec![".git".into()]);
    let root = project_root(dir, &markers);
    shape.root = root.as_ref().map(|r| shown(r));
    let main = root.as_deref().map(super::main_root);
    let trust_keys: Vec<&Path> = [Some(dir), root.as_deref(), main.as_deref()]
        .into_iter()
        .flatten()
        .collect();
    let given = trust(&user, &trust_keys);
    let trust = given.as_ref().map(|(_, level)| level.clone());
    let trusted = trust.as_deref() == Some("trusted");

    let mut layers = vec![];
    if let Some(v) = system {
        layers.push(Layer {
            file: source(&system_file, Origin::Managed, false),
            value: v,
            on: true,
        });
    }
    layers.push(Layer {
        file: source(&user_file, Origin::User, true),
        value: user.clone(),
        on: true,
    });
    let project_dirs: Vec<PathBuf> = match &root {
        Some(r) => ancestors(dir)
            .into_iter()
            .filter(|d| d.starts_with(r))
            .collect(),
        None => vec![dir.to_owned()],
    };
    for d in &project_dirs {
        let f = d.join(".codex/config.toml");
        if d.join(".codex") == home {
            continue;
        }
        let alone = !f.exists() && d.join(".codex/hooks.json").exists();
        let value = toml_file(&f, &mut notes);
        if let Some(v) = value.or_else(|| alone.then(|| json!({}))) {
            layers.push(Layer {
                file: source(&f, Origin::Project, true),
                value: v,
                on: trusted,
            });
        }
    }
    for l in layers.iter().filter(|l| !l.on) {
        let what = if l.file.present {
            format!("{} and the hooks beside it", l.file.path)
        } else {
            format!("the hooks beside {}", l.file.path)
        };
        notes.push(format!(
            "The project is not trusted in {}: {what} are not used",
            shown(&user_file),
        ));
    }
    // Where hooks and settings can go: the user's files, and the folder's
    // own project files.
    shape.files = super::once(vec![
        source(&user_file, Origin::User, false),
        source(&home.join("hooks.json"), Origin::User, true),
        source(&dir.join(".codex/config.toml"), Origin::Project, false),
        source(&dir.join(".codex/hooks.json"), Origin::Project, true),
    ]);
    let effective = |key: &[&str]| decided(&layers, key).map(|(value, _)| value);

    shape.instructions = instructions(roots, dir, &project_dirs, &trust, &layers, &mut notes);
    shape.skills = skills(roots, &project_dirs, &user, &effective);
    shape.hooks = hooks(roots, &layers, &user, &mut notes);
    let off = |key| match decided(&layers, &["features", key]) {
        Some((Value::Bool(false), file)) => Some(file),
        _ => None,
    };
    if let Some(file) = off("hooks").or_else(|| off("codex_hooks")) {
        for h in &mut shape.hooks {
            h.on = false;
        }
        notes.push(format!("features.hooks is off in {file}: no hook runs"));
    }
    shape.settings = settings(&layers, given);
    shape.servers = servers(&layers, &user_file);
    if user["plugins"]
        .as_object()
        .is_some_and(|p| p.values().any(|v| v["enabled"] != Value::Bool(false)))
    {
        notes.push(format!(
            "Plugins are on, by {}: their skills, hooks and servers are not shown",
            shown(&user_file)
        ));
    }
    shape.notes = notes;
    shape
}

fn instructions(
    roots: &Roots,
    dir: &Path,
    project_dirs: &[PathBuf],
    trust: &Option<String>,
    layers: &[Layer],
    notes: &mut Vec<String>,
) -> Vec<Instruction> {
    let decided = |key: &[&str]| decided(layers, key);
    let effective = |key: &[&str]| decided(key).map(|(value, _)| value);
    let home = codex_home(roots);
    let mut out = vec![];
    // The user's file: the override when it says something.
    let blank = |p: &Path| super::reading::text(p).is_ok_and(|t| t.trim().is_empty());
    let over = home.join("AGENTS.override.md");
    let main = home.join("AGENTS.md");
    // One it may not read it passes over here, and not in a project (0.179.0).
    let denied = super::reading::bytes(&over)
        .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
    let override_wins = over.is_file() && !blank(&over) && !denied;
    if let Some(mut i) = instruction(&over, Origin::User, Load::Start) {
        if blank(&over) {
            i.load = Load::Off;
            i.why = Some(if main.is_file() {
                "blank, so AGENTS.md is read".into()
            } else {
                "blank".into()
            });
        }
        out.push(i);
    }
    if let Some(mut i) = instruction(&main, Origin::User, Load::Start) {
        if override_wins {
            i.load = Load::Off;
            i.why = Some(format!("{} is read instead", shown(&over)));
        } else if blank(&main) {
            i.load = Load::Off;
            i.why = Some("blank".into());
        }
        out.push(i);
    }
    if let Some((Value::String(file), from)) = decided(&["model_instructions_file"])
        && let Some(mut i) = instruction(Path::new(&file), Origin::User, Load::Start)
    {
        i.from = Some(from);
        i.why = Some("model_instructions_file: in place of the model's own".into());
        out.push(i);
    }
    // The project's files, one per folder, sharing a budget.
    let (fallbacks, fallbacks_from) = decided(&["project_doc_fallback_filenames"])
        .map(|(v, from)| (strings(&v).unwrap_or_default(), Some(from)))
        .unwrap_or_default();
    let fallbacks: Vec<String> = fallbacks
        .into_iter()
        .filter(|n| !n.contains('/') && !n.contains('\0') && n != "." && n != "..")
        .collect();
    let (budget, set_in) = decided(&["project_doc_max_bytes"])
        .and_then(|(v, from)| Some((v.as_u64()?, format!(", set in {from}"))))
        .unwrap_or((DOC_BUDGET, String::new()));
    let untrusted = trust.as_deref() == Some("untrusted");
    let mut used = 0u64;
    for d in project_dirs {
        let names = ["AGENTS.override.md".to_owned(), "AGENTS.md".to_owned()]
            .into_iter()
            .chain(fallbacks.iter().cloned());
        let path = names.map(|n| d.join(n)).find(|p| {
            notes.extend(odd(p));
            p.is_file()
        });
        let Some(path) = path else {
            continue;
        };
        let Some(mut i) = instruction(&path, Origin::Project, Load::Start) else {
            continue;
        };
        let file_name = path.file_name().unwrap_or_default().to_string_lossy();
        let own = ["AGENTS.override.md", "AGENTS.md"].contains(&&*file_name);
        if !own && fallbacks.iter().any(|name| *name == file_name) {
            i.from.clone_from(&fallbacks_from);
        }
        if untrusted {
            i.load = Load::Off;
            let file = home.join("config.toml");
            i.why = Some(format!(
                "the project is marked untrusted in {}",
                shown(&file)
            ));
        } else if budget == 0 {
            i.load = Load::Off;
            i.why = Some(format!("project_doc_max_bytes is 0{set_in}"));
        } else if blank(&path) {
            i.load = Load::Off;
            i.why = Some(if file_name == "AGENTS.override.md" {
                "blank, and AGENTS.md here is not read".into()
            } else {
                "blank".into()
            });
        } else if i.load == Load::Off {
            // It may not be read, and nothing else is read in its place.
        } else if used >= budget {
            i.load = Load::Off;
            i.why = Some(format!(
                "past the {} KiB the project's files share{set_in}",
                budget / 1024
            ));
        } else {
            if used + i.bytes > budget {
                i.reads = Some(budget - used);
                i.why = Some(format!(
                    "cut after {} bytes: the project's files share {} KiB{set_in}",
                    budget - used,
                    budget / 1024
                ));
            } else if file_name != "AGENTS.md" {
                i.why = Some(format!("{file_name} stands in for AGENTS.md here"));
            }
            used += i.bytes;
        }
        if d.as_path() == dir && i.origin == Origin::Project {
            i.origin = Origin::Project;
        }
        out.push(i);
    }
    // Memories.
    let memories_on = effective(&["features", "memories"]) == Some(Value::Bool(true))
        || effective(&["features", "memory_tool"]) == Some(Value::Bool(true));
    let unused = decided(&["memories", "use_memories"]).filter(|(on, _)| *on == Value::Bool(false));
    let folder = if effective(&["memories", "version"]).and_then(|v| v.as_str().map(str::to_owned))
        == Some("v2".into())
    {
        "memories_v2"
    } else {
        "memories"
    };
    if let Some(mut i) = instruction(
        &home.join(folder).join("memory_summary.md"),
        Origin::Memory,
        Load::Start,
    ) {
        i.reads = (i.bytes > MEMORY_BYTES).then_some(MEMORY_BYTES);
        i.why = Some(match (memories_on, unused) {
            (true, None) => "about 2,500 tokens of it".into(),
            (true, Some((_, file))) => format!("memories.use_memories is off in {file}"),
            (false, _) => match decided(&["features", "memories"]) {
                Some((_, file)) => format!("features.memories is off in {file}"),
                None => "features.memories is not on".into(),
            },
        });
        if i.why.as_deref() != Some("about 2,500 tokens of it") {
            i.load = Load::Off;
        }
        out.push(i);
    }
    out
}

/// The skill in the folder `at`, off with the reason when Codex leaves it out.
fn skill(at: &Path, origin: Origin) -> Option<SeenSkill> {
    let file = at.join("SKILL.md");
    let own = at.file_name().unwrap_or_default().to_string_lossy();
    if !file.is_file() {
        return None;
    }
    let text = match super::reading::text(&file) {
        Ok(text) => text,
        Err(why) => return super::unread_skill(&file, origin, &own, &why),
    };
    let front = front(&text, Of::CodexSkill);
    let said = |key: &str| {
        let value = front.as_ref().ok()?.get(key);
        value.filter(|value| !value.is_empty()).cloned()
    };
    let name = said("name").unwrap_or_else(|| own.into_owned());
    let why = if file.is_symlink() {
        Some("its SKILL.md is a link, which Codex passes by".to_owned())
    } else if front == Err(Unread::Long) {
        Some(LONG.to_owned())
    } else if front.is_err() {
        Some("it has no front matter that Codex can read, so Codex leaves it out".to_owned())
    } else if said("description").is_none() {
        Some("it has no description, so Codex leaves it out".to_owned())
    } else if name.chars().count() > LONGEST_NAME {
        Some(format!(
            "its name is over {LONGEST_NAME} characters, so Codex leaves it out"
        ))
    } else {
        None
    };
    // What it says of itself for Codex alone; `disable-model-invocation` in
    // the front matter does nothing there.
    let (load, why) = match why {
        Some(why) => (Load::Off, Some(why)),
        None => {
            let own = super::reading::text(&at.join("agents/openai.yaml"));
            super::when(own.is_ok_and(|text| codex_waits(&text)))
        }
    };
    Some(SeenSkill {
        name,
        description: said("description").unwrap_or_default(),
        path: shown(&file),
        target: super::target(at).map(|path| shown(&path)),
        origin,
        load,
        basis: (front == Err(Unread::Long)).then_some(Basis::Unknown),
        why,
        ..SeenSkill::default()
    })
}

/// Every `SKILL.md` under `folder`, at most six folders down, leaving out
/// hidden folders below it.
fn scan(folder: &Path, origin: Origin, follow: bool) -> Vec<SeenSkill> {
    let mut out = vec![];
    let mut dirs = vec![(folder.to_owned(), 0usize)];
    let mut seen = 0usize;
    while let Some((d, depth)) = dirs.pop() {
        seen += 1;
        if seen > 2000 {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&d) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries.iter().rev() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let is_link = e.file_type().is_ok_and(|t| t.is_symlink());
            if e.path().is_dir() && (follow || !is_link) && depth + 1 < SCAN_DEPTH {
                dirs.push((e.path(), depth + 1));
            }
        }
        if d != folder
            && let Some(mut s) = skill(&d, origin)
        {
            if s.why.is_none()
                && let Ok(rest) = d.strip_prefix(folder)
                && rest.components().count() > 1
            {
                s.why = Some(format!("found in {}", rest.display()));
            }
            out.push(s);
        }
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn skills(
    roots: &Roots,
    project_dirs: &[PathBuf],
    user: &Value,
    effective: &dyn Fn(&[&str]) -> Option<Value>,
) -> Vec<SeenSkill> {
    let home = codex_home(roots);
    let mut all = vec![];
    for d in project_dirs.iter().rev() {
        let f = d.join(".codex");
        if f != home {
            all.extend(scan(&f.join("skills"), Origin::Project, true));
        }
    }
    all.extend(scan(&home.join("skills"), Origin::User, true));
    all.extend(scan(
        &roots.home.dir.join(".agents/skills"),
        Origin::User,
        true,
    ));
    if effective(&["skills", "bundled", "enabled"]) != Some(Value::Bool(false)) {
        let mut bundled = scan(&home.join("skills/.system"), Origin::Plugin, false);
        for s in bundled.iter_mut().filter(|s| s.load == Load::Start) {
            s.why = Some("comes with Codex".into());
        }
        all.extend(bundled);
    }
    all.extend(scan(
        &roots.codex_system.join("skills"),
        Origin::Managed,
        true,
    ));
    for d in project_dirs {
        all.extend(scan(&d.join(".agents/skills"), Origin::Project, true));
    }
    // The same files reached two ways are one skill, by one that Codex takes.
    all.sort_by_key(|s| s.load == Load::Off);
    let mut real_seen: Vec<PathBuf> = vec![];
    all.retain(|s| {
        let real = Path::new(&s.path)
            .canonicalize()
            .unwrap_or_else(|_| PathBuf::from(&s.path));
        if real_seen.contains(&real) {
            false
        } else {
            real_seen.push(real);
            true
        }
    });
    // [[skills.config]] in the user's file switches skills by name or path.
    let off = format!(
        "switched off by skills.config in {}",
        shown(&home.join("config.toml"))
    );
    let before: Vec<_> = all.iter().map(|s| (s.load, s.why.clone())).collect();
    for entry in user["skills"]["config"].as_array().into_iter().flatten() {
        let on = entry["enabled"].as_bool().unwrap_or(true);
        for (s, before) in all.iter_mut().zip(&before) {
            let named = entry["name"].as_str() == Some(s.name.as_str());
            let pathed = entry["path"].as_str() == Some(s.path.as_str());
            if named || pathed {
                if on {
                    if s.why.as_ref() == Some(&off) {
                        (s.load, s.why) = before.clone();
                    }
                } else {
                    s.load = Load::Off;
                    s.why = Some(off.clone());
                }
            }
        }
    }
    all
}

/// The snake-case name Codex keys a hook's state by.
fn snake(event: &str) -> String {
    let mut out = String::new();
    for (i, c) in event.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

fn state_key(file: &str, event: &str, group: usize, index: usize) -> String {
    format!("{file}:{}:{group}:{index}", snake(event))
}

/// The hash Codex trusts a command hook at: its event, matcher and the
/// handler as Codex reads it, as sorted, compact JSON.
pub fn trust_hash(event: &str, matcher: Option<&str>, h: &Value) -> Option<String> {
    if h["type"].as_str().unwrap_or("command") != "command" {
        return None;
    }
    let timeout = h["timeout"].as_u64().or_else(|| h["timeoutSec"].as_u64());
    let timeout = match event {
        "SessionEnd" | "Interrupt" => timeout.unwrap_or(1).clamp(1, 3),
        _ => timeout.unwrap_or(DEFAULT_TIMEOUT).max(1),
    };
    let mut handler = json!({
        "type": "command",
        "command": h["command"].as_str()?,
        "timeout": timeout,
        "async": h["async"].as_bool().unwrap_or(false),
    });
    if let Some(s) = h["statusMessage"].as_str() {
        handler["statusMessage"] = json!(s);
    }
    let context = matches!(
        event,
        "PreToolUse" | "PostToolUse" | "SessionStart" | "UserPromptSubmit" | "SubagentStart"
    );
    if let Some(n) = h["additionalContextLimit"].as_u64()
        && context
        && n != DEFAULT_CONTEXT_LIMIT
    {
        handler["additionalContextLimit"] = json!(n);
    }
    let mut identity = json!({"event_name": snake(event), "hooks": [handler]});
    if let Some(m) = matcher {
        identity["matcher"] = json!(m);
    }
    identity.sort_all_objects();
    let bytes = serde_json::to_vec(&identity).ok()?;
    let hex: String = Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Some(format!("sha256:{hex}"))
}

fn hooks(roots: &Roots, layers: &[Layer], user: &Value, notes: &mut Vec<String>) -> Vec<Hook> {
    let state = &user["hooks"]["state"];
    // Where the user's trust is kept, in the project and in each hook.
    let kept = shown(&codex_home(roots).join("config.toml"));
    let mut out = vec![];
    for layer in layers {
        let folder = Path::new(&layer.file.path)
            .parent()
            .map(Path::to_owned)
            .unwrap_or_default();
        let json_file = folder.join("hooks.json");
        let mut from: Vec<(String, Value)> = vec![];
        if let Some(v) = super::json_file(&json_file, notes) {
            from.push((shown(&json_file), v));
        }
        if layer.value["hooks"]
            .as_object()
            .is_some_and(|o| o.keys().any(|k| k != "state"))
        {
            from.push((layer.file.path.clone(), layer.value.clone()));
        }
        for (file, v) in from {
            for mut h in super::claude::hooks_in(&file, layer.file.origin, &v, layer.on) {
                if h.at.event == "state" {
                    continue;
                }
                let key = state_key(&file, &h.event, h.at.group, h.at.index);
                let s = &state[&key];
                if s["enabled"] == Value::Bool(false) {
                    h.on = false;
                }
                let handler = &v["hooks"][&h.event][h.at.group]["hooks"][h.at.index];
                h.timeout = h.timeout.or_else(|| handler["timeoutSec"].as_u64());
                let managed = layer.file.origin == Origin::Managed;
                if !managed && h.on && layer.on {
                    let current = trust_hash(&h.event, h.matcher.as_deref(), handler);
                    let trusted = s["trusted_hash"].as_str();
                    h.note = match (current, trusted) {
                        (Some(c), Some(t)) if c == t => None,
                        (Some(_), Some(_)) => Some(format!(
                            "changed since it was trusted in {kept}: review it in Codex's /hooks"
                        )),
                        (Some(_), None) => Some(format!(
                            "not trusted yet in {kept}: review it in Codex's /hooks"
                        )),
                        (None, _) => Some("Codex does not run this kind of hook".into()),
                    };
                }
                if !layer.on {
                    h.note = Some(format!("the project is not trusted in {kept}"));
                }
                out.push(h);
            }
        }
    }
    out
}

fn settings(layers: &[Layer], trust: Option<(String, String)>) -> Vec<Setting> {
    const SHOWN_ELSEWHERE: &[&str] = &["projects", "hooks", "mcp_servers", "notice", "skills"];
    let mut out: Vec<Setting> = vec![];
    for layer in layers {
        let Some(map) = layer.value.as_object() else {
            continue;
        };
        let mut add = |key: String, value: &Value| {
            out.push(Setting {
                key,
                value: dates_as_text(value),
                file: layer.file.path.clone(),
                origin: layer.file.origin,
                overridden: !layer.on,
                ..Setting::default()
            })
        };
        for (key, value) in map {
            if SHOWN_ELSEWHERE.contains(&key.as_str()) {
                continue;
            }
            match value.as_object() {
                Some(inner) if !inner.is_empty() && date(value).is_none() => {
                    for (k, x) in inner {
                        add(format!("{key}.{k}"), x);
                    }
                }
                _ => add(key.clone(), value),
            }
        }
        if layer.file.origin == Origin::User
            && let Some((project, level)) = &trust
        {
            add(format!("projects.{project}.trust_level"), &json!(level));
        }
    }
    let n = out.len();
    for i in 0..n {
        if out[i].overridden {
            continue;
        }
        out[i].overridden = out[i + 1..]
            .iter()
            .any(|s| s.key == out[i].key && !s.overridden);
    }
    out
}

/// The servers of `layers`; the project's trust is kept in `user_file`.
fn servers(layers: &[Layer], user_file: &Path) -> Vec<Server> {
    let mut out: Vec<Server> = vec![];
    for layer in layers {
        for (name, v) in layer.value["mcp_servers"].as_object().into_iter().flatten() {
            let on = layer.on && v["enabled"] != Value::Bool(false);
            for earlier in out.iter_mut().filter(|s| s.name == *name) {
                if layer.on {
                    earlier.on = false;
                    earlier.why = Some(format!("{} sets it again", layer.file.path));
                }
            }
            out.push(Server {
                name: name.clone(),
                run: super::claude::server_run(v),
                file: layer.file.path.clone(),
                origin: layer.file.origin,
                on,
                why: if !layer.on {
                    Some(format!(
                        "the project is not trusted in {}",
                        shown(user_file)
                    ))
                } else if !on {
                    Some("enabled = false".into())
                } else {
                    None
                },
                ..Server::default()
            });
        }
    }
    out
}

/// The file with each hook's switch and trust: a change to any `hooks.json`
/// writes it too.
pub fn switches(roots: &Roots) -> PathBuf {
    codex_home(roots).join("config.toml")
}

/// Changes a hook in a `hooks.json`. Codex keys each hook's switch and
/// trust by its place in the file, so when hooks move, their entries in
/// `[hooks.state]` move with them.
pub fn hook_edit(roots: &Roots, e: &HookEdit) -> Result<HookEdited, Error> {
    let file = edit::path(roots, &e.file)?;
    if file.file_name().is_none_or(|n| n != "hooks.json") {
        return Err(Error::new(
            INVALID,
            "Codex hooks are changed in a hooks.json",
        ));
    }
    let config = switches(roots);
    let v = edit::json_value(&file)?;
    let key_file = shown(&file);
    let mut settings = edit::text_in(&config)?;
    if let (HookChange::Remove { at, .. }, Some(text)) = (&e.change, &mut settings) {
        // What is kept of a hook goes with it, and nothing beside that.
        let key = state_key(&key_file, &at.event, at.group, at.index);
        let way = ["hooks", "state", &key].map(|name| (name.to_owned(), None));
        *text = cut(&config, text, &[way.to_vec()])?;
    }
    let mut doc = settings.map(|text| parsed(&config, &text)).transpose()?;
    // Each handler of the events touched, with its state, by place.
    let mut events: Vec<String> = match &e.change {
        HookChange::Add { hook } => vec![hook.event.clone()],
        HookChange::Set { at, hook, .. } => vec![at.event.clone(), hook.event.clone()],
        HookChange::Remove { at, .. } | HookChange::Switch { at, .. } => vec![at.event.clone()],
    };
    events.dedup();
    let touched: Vec<&str> = events.iter().map(String::as_str).collect();
    let mut v = edit::formed(&file, v, &touched)?;
    let mut states: Vec<(String, Value, Option<toml_edit::Item>)> = vec![];
    for event in &events {
        let groups = v["hooks"][event].as_array().cloned().unwrap_or_default();
        for (g, group) in groups.iter().enumerate() {
            for (i, h) in group["hooks"].as_array().into_iter().flatten().enumerate() {
                let key = state_key(&key_file, event, g, i);
                let item = take_state(&mut doc, &key);
                let mut tagged = h.clone();
                tagged["__ahjo"] = json!(states.len());
                states.push((event.clone(), h.clone(), item));
                v["hooks"][event][g]["hooks"][i] = tagged;
            }
        }
    }
    let mut switch: Option<(usize, bool)> = None;
    match &e.change {
        HookChange::Add { hook } => {
            edit::known_event("codex", &hook.event)?;
            let (matcher, h) = edit::new_hook(hook)?;
            edit::insert(&mut v, &hook.event, matcher.as_deref(), h);
        }
        HookChange::Set { at, was, hook } => {
            edit::known_event("codex", &hook.event)?;
            edit::set(&mut v, &key_file, at, was, hook)?;
        }
        HookChange::Remove { at, was } => {
            edit::take(&mut v, &key_file, at, was)?;
        }
        HookChange::Switch { at, was, on } => {
            let group = &v["hooks"][&at.event][at.group];
            let h = &group["hooks"][at.index];
            let matcher = edit::group_matcher(group);
            if !edit::is_it(&key_file, &at.event, (matcher, h), was) {
                return Err(Error::new(
                    STALE,
                    "the hook changed since it was read; read it again",
                ));
            }
            switch = h["__ahjo"].as_u64().map(|n| (n as usize, *on));
        }
    }
    // Put the states back at each handler's new place.
    for event in &events {
        let groups = v["hooks"][event].as_array().cloned().unwrap_or_default();
        for (g, group) in groups.iter().enumerate() {
            for (i, h) in group["hooks"].as_array().into_iter().flatten().enumerate() {
                let key = state_key(&key_file, event, g, i);
                if let Some(n) = h["__ahjo"].as_u64().map(|n| n as usize) {
                    let mut item = states[n].2.clone();
                    if let Some((m, on)) = switch
                        && m == n
                    {
                        let table = item
                            .get_or_insert_with(|| toml_edit::Item::Table(toml_edit::Table::new()));
                        if on {
                            if let Some(t) = table.as_table_like_mut() {
                                t.remove("enabled");
                            }
                        } else {
                            let table = table.as_table_like_mut().ok_or_else(|| {
                                Error::new(
                                    INVALID,
                                    format!(
                                        "{} has this hook's state in a form Ahjo does not know: change the file itself",
                                        config.display()
                                    ),
                                )
                            })?;
                            table.insert("enabled", toml_edit::value(false));
                        }
                        if table.as_table_like().is_some_and(|t| t.is_empty()) {
                            item = None;
                        }
                    }
                    if let Some(item) = item {
                        put_state(&mut doc, &key, item);
                    }
                }
                if let Some(o) = v["hooks"][event][g]["hooks"][i].as_object_mut() {
                    o.shift_remove("__ahjo");
                }
            }
        }
    }
    let mut text =
        serde_json::to_string_pretty(&v).map_err(|e| Error::new(INVALID, e.to_string()))?;
    text.push('\n');
    edit::save_text(&file, &text)?;
    if let Some(d) = doc {
        edit::save_text(&config, &d.to_string())?;
    }
    Ok(HookEdited {
        file: e.file.clone(),
    })
}

/// The TOML `text` of the file `p`.
fn parsed(p: &Path, text: &str) -> Result<toml_edit::DocumentMut, Error> {
    text.parse().map_err(|e| unparsed(p, text, &e))
}

fn unparsed(p: &Path, text: &str, e: &toml_edit::TomlError) -> Error {
    // Its own words quote the line, which may hold a secret.
    let what = format!("TOML{}", super::line_of(text, e.span()));
    Error::new(INVALID, super::unread(p, &what))
}

fn take_state(doc: &mut Option<toml_edit::DocumentMut>, key: &str) -> Option<toml_edit::Item> {
    let d = doc.as_mut()?;
    let state = d.get_mut("hooks")?.get_mut("state")?.as_table_like_mut()?;
    state.remove(key)
}

fn put_state(doc: &mut Option<toml_edit::DocumentMut>, key: &str, item: toml_edit::Item) {
    let d = doc.get_or_insert_with(toml_edit::DocumentMut::new);
    if d.get("hooks").and_then(|h| h.as_table_like()).is_none() {
        d["hooks"] = toml_edit::Item::Table(toml_edit::Table::new());
    }
    if d["hooks"]
        .get("state")
        .and_then(|s| s.as_table_like())
        .is_none()
    {
        let mut t = toml_edit::Table::new();
        t.set_implicit(false);
        d["hooks"]["state"] = toml_edit::Item::Table(t);
    }
    if let Some(t) = d["hooks"]["state"].as_table_like_mut() {
        t.insert(key, item);
    }
}

/// Sets the setting the `names` lead to in a Codex `config.toml`, keeping the
/// rest of the file as written, with its comments; `null` takes it out.
pub fn setting_edit(file: &Path, names: &[&str], value: &Value) -> Result<(), Error> {
    let text = edit::text_in(file)?.unwrap_or_default();
    let now = value_at(file, &text, names)?;
    let way: Way = names.iter().map(|k| ((*k).to_owned(), None)).collect();
    let go = match value {
        Value::Null => vec![way],
        value => dropped(file, &text, way, value, &now)?,
    };
    let text = cut(file, &text, &go)?;
    let now = value_at(file, &text, names)?;
    if value.is_null() && now.is_null() {
        return edit::save_text(file, &text);
    }
    // To `toml_edit` the comments a file starts with are its first entry's: a
    // new one would go above them.
    let (top, rest) = text.split_at(top_comments(&text));
    let mut doc = parsed(file, rest)?;
    let (last, path) = names
        .split_last()
        .ok_or_else(|| Error::new(INVALID, "no key"))?;
    let mut table: &mut dyn toml_edit::TableLike = doc.as_table_mut();
    for k in path {
        if table.get(k).and_then(|i| i.as_table_like()).is_none() {
            table.insert(k, toml_edit::Item::Table(toml_edit::Table::new()));
        }
        table = table
            .get_mut(k)
            .and_then(|i| i.as_table_like_mut())
            .expect("a table");
    }
    if value.is_null() {
        // In a table on one line, where there was nothing to cut.
        table.remove(last);
    } else {
        put_value(table, last, value, &now, edit::ends_with_cr(&text))?;
    }
    let line_ends = top.is_empty() || top.ends_with('\n');
    let text = format!("{top}{}{doc}", if line_ends { "" } else { "\n" });
    edit::save_text(file, &text)
}

/// What the TOML `text` of `file` has where `names` lead, `null` for nothing.
fn value_at(file: &Path, text: &str, names: &[&str]) -> Result<Value, Error> {
    let all = super::toml_value(file, text).map_err(|e| Error::new(INVALID, e))?;
    let at = names.iter().try_fold(&all, |v, name| v.get(name));
    Ok(at.cloned().unwrap_or_default())
}

/// The way to an entry of a TOML file: a name in each table, and which item
/// where that is a list of tables.
type Way = Vec<(String, Option<usize>)>;

/// What `way` leads to in `table`, with its key; none when it is not there or
/// in a table written as a value, which has no lines of its own.
fn entry<'a>(
    mut table: &'a toml_edit::Table,
    way: &[(String, Option<usize>)],
) -> Option<(&'a toml_edit::Key, &'a toml_edit::Item)> {
    let ((last, _), above) = way.split_last()?;
    for (name, item) in above {
        table = match item {
            None => table.get(name)?.as_table()?,
            Some(n) => table.get(name)?.as_array_of_tables()?.get(*n)?,
        };
    }
    table.get_key_value(last)
}

/// A header or an entry of a TOML file, by the bytes it takes.
struct Piece {
    at: std::ops::Range<usize>,
    header: bool,
}

/// Adds the pieces that make up `item` under `key`.
fn pieces(key: &toml_edit::Key, item: &toml_edit::Item, out: &mut Vec<Piece>) {
    match item {
        toml_edit::Item::None => {}
        toml_edit::Item::Value(value) => {
            if let (Some(key), Some(value)) = (key.span(), value.span()) {
                let at = key.start..value.end;
                out.push(Piece { at, header: false });
            }
        }
        toml_edit::Item::Table(table) => pieces_of(table, out),
        toml_edit::Item::ArrayOfTables(list) => {
            list.iter().for_each(|table| pieces_of(table, out));
        }
    }
}

fn pieces_of(table: &toml_edit::Table, out: &mut Vec<Piece>) {
    if !table.is_implicit()
        && !table.is_dotted()
        && let Some(at) = table.span()
    {
        out.push(Piece { at, header: true });
    }
    for (name, _) in table.iter() {
        if let Some((key, item)) = table.get_key_value(name) {
            pieces(key, item, out);
        }
    }
}

/// `text` without what each way in `go` leads to: its lines, those between a
/// table's header and its last entry, and the comments that touch it from
/// above. What stands above an empty line stays, and so do the comments
/// before the first entry, which may be about the whole file.
fn cut(file: &Path, text: &str, go: &[Way]) -> Result<String, Error> {
    let doc = toml_edit::Document::parse(text).map_err(|e| unparsed(file, text, &e))?;
    // Where each piece that goes starts, and which way led to it.
    let mut goes = std::collections::HashMap::new();
    for (n, way) in go.iter().enumerate() {
        let mut found = vec![];
        match (entry(doc.as_table(), way), way.last()) {
            (Some((_, list)), Some((_, Some(item)))) => {
                let table = list.as_array_of_tables().and_then(|list| list.get(*item));
                table.into_iter().for_each(|t| pieces_of(t, &mut found));
            }
            (Some((key, item)), _) => pieces(key, item, &mut found),
            (None, _) => {}
        }
        goes.extend(found.into_iter().map(|piece| (piece.at.start, n)));
    }
    let mut all = vec![];
    for (name, _) in doc.as_table().iter() {
        if let Some((key, item)) = doc.as_table().get_key_value(name) {
            pieces(key, item, &mut all);
        }
    }
    all.sort_by_key(|piece| piece.at.start);

    let line_start = |at: usize| text[..at].rfind('\n').map_or(0, |n| n + 1);
    let line_end = |at: usize| text[at..].find('\n').map_or(text.len(), |n| at + n + 1);
    let above = |at: usize| line_start(at.saturating_sub(1));
    let blank = |line: &str| line.trim().is_empty();
    let mut out = String::new();
    // Up to where the text is dealt with, where the piece before ends, and
    // which way led to the table it is in, if that goes.
    let (mut done, mut before, mut inside) = (0, None, None);
    for Piece { at, header } in all {
        let end = line_end(at.end);
        let goes = goes.get(&at.start);
        if goes.is_some() {
            let mut from = line_start(at.start);
            if goes == inside {
                from = done;
            } else {
                let least = before.unwrap_or(0);
                while before.is_some()
                    && from > least
                    && text[above(from)..from].trim_start().starts_with('#')
                {
                    from = above(from);
                }
            }
            out.push_str(&text[done..from.max(done)]);
            done = end;
            // Of the empty lines around it one is enough, and none at the end.
            let last = out.split_inclusive('\n').next_back();
            if let Some(last) = last.filter(|line| blank(line)).map(str::len) {
                if end == text.len() {
                    out.truncate(out.len() - last);
                } else if blank(&text[end..line_end(end)]) {
                    done = line_end(end);
                }
            }
        }
        inside = if header { goes } else { inside };
        before = Some(end);
    }
    out.push_str(&text[done..]);
    Ok(out)
}

/// The entries that are in `file` and not in `value`, which is to go where
/// `way` leads and `now` is.
fn dropped(
    file: &Path,
    text: &str,
    way: Way,
    value: &Value,
    now: &Value,
) -> Result<Vec<Way>, Error> {
    let doc = toml_edit::Document::parse(text).map_err(|e| unparsed(file, text, &e))?;
    let mut out = vec![];
    if let Some((_, item)) = entry(doc.as_table(), &way) {
        drops(item, &way, value, now, &mut out);
    }
    Ok(out)
}

fn drops(item: &toml_edit::Item, way: &Way, value: &Value, now: &Value, out: &mut Vec<Way>) {
    if let Some(table) = item.as_table() {
        drops_of(table, way, value, now, out);
    }
    if let (Some(list), Some(new), Some(now)) =
        (item.as_array_of_tables(), tables(value), now.as_array())
    {
        // Those that are the same from the start on and from the end back
        // stay; of the ones between, as many as are too many go.
        let same = |(a, b): &(&Value, &Value)| a == b;
        let first = now.iter().zip(new).take_while(same).count();
        let (now_left, new_left) = (&now[first..], &new[first..]);
        let last = now_left.iter().rev().zip(new_left.iter().rev());
        let last = last.take_while(same).count();
        let changed = new_left.len() - last;
        for n in first..now.len() - last {
            let mut way = way.clone();
            if let Some(end) = way.last_mut() {
                end.1 = Some(n);
            }
            match list.get(n) {
                Some(table) if n < first + changed => {
                    drops_of(table, &way, &new[n], &now[n], out);
                }
                _ => out.push(way),
            }
        }
    }
}

fn drops_of(table: &toml_edit::Table, way: &Way, value: &Value, now: &Value, out: &mut Vec<Way>) {
    let Some(entries) = value.as_object().filter(|_| date(value).is_none()) else {
        return;
    };
    for (name, item) in table.iter() {
        let way = [way.as_slice(), &[(name.to_owned(), None)]].concat();
        match entries.get(name) {
            Some(value) => drops(item, &way, value, &now[name], out),
            None => out.push(way),
        }
    }
}

/// The items of a value that can be a list of tables.
fn tables(value: &Value) -> Option<&Vec<Value>> {
    let table = |v: &Value| v.is_object() && date(v).is_none();
    let list = value.as_array()?;
    (!list.is_empty() && list.iter().all(table)).then_some(list)
}

/// Puts `value` at `name` in `table`, where the file has `now`. A table, and
/// each in a list of them, is changed entry by entry, so that what stays in it
/// stays as written. `one_line`: a text's line ends are escaped, as the file's
/// own are not the ones it has.
fn put_value(
    table: &mut dyn toml_edit::TableLike,
    name: &str,
    value: &Value,
    now: &Value,
    one_line: bool,
) -> Result<(), Error> {
    if now == value {
        return Ok(());
    }
    if value.is_object()
        && date(value).is_none()
        && let Some(old) = table.get_mut(name).and_then(|i| i.as_table_like_mut())
    {
        return put_entries(old, value, now, one_line);
    }
    if let Some(new) = tables(value)
        && let Some(list) = table.get_mut(name).and_then(|i| i.as_array_of_tables_mut())
    {
        for (n, value) in new.iter().enumerate() {
            if let Some(old) = list.get_mut(n) {
                put_entries(old, value, &now[n], one_line)?;
            } else {
                let mut added = toml_edit::Table::new();
                put_entries(&mut added, value, &Value::Null, one_line)?;
                list.push(added);
            }
        }
        return Ok(());
    }
    let mut new = toml_value(value, one_line)?;
    match table.get_mut(name).and_then(|i| i.as_value_mut()) {
        Some(old) => {
            *new.decor_mut() = old.decor().clone();
            *old = new;
        }
        None => {
            table.insert(name, toml_edit::Item::Value(new));
        }
    }
    Ok(())
}

/// Makes the entries of `table`, which are `now`, those of the object `value`.
fn put_entries(
    table: &mut dyn toml_edit::TableLike,
    value: &Value,
    now: &Value,
    one_line: bool,
) -> Result<(), Error> {
    // Only in a table on one line: the others' were cut.
    let had: Vec<String> = table.iter().map(|(k, _)| k.to_owned()).collect();
    for k in had.iter().filter(|k| value.get(k.as_str()).is_none()) {
        table.remove(k);
    }
    for (k, x) in value.as_object().into_iter().flatten() {
        put_value(table, k, x, &now[k.as_str()], one_line)?;
    }
    Ok(())
}

/// How much of a TOML file is its comments at the top. Those right above the
/// first entry, with no empty line between, are about that entry; they count
/// only if there is none.
fn top_comments(text: &str) -> usize {
    let (mut top, mut at) = (0, 0);
    for line in text.split_inclusive('\n') {
        let words = line.trim();
        if !words.is_empty() && !words.starts_with('#') {
            return top;
        }
        at += line.len();
        if words.is_empty() {
            top = at;
        }
    }
    at
}

/// `v` with each date in it as the text the file has.
pub fn dates_as_text(v: &Value) -> Value {
    if let Some(date) = date(v) {
        return date.into();
    }
    match v {
        Value::Array(list) => list.iter().map(dates_as_text).collect(),
        Value::Object(map) => {
            let texts = map.iter().map(|(k, x)| (k.clone(), dates_as_text(x)));
            texts.collect::<serde_json::Map<_, _>>().into()
        }
        other => other.clone(),
    }
}

/// `given` with a text that reads as a date made one, where `now`, what the
/// file has there, is a date.
pub fn text_as_dates(given: Value, now: Option<&Value>) -> Value {
    let Some(now) = now else {
        return given;
    };
    match given {
        Value::String(text) if date(now).is_some() => match text.parse::<toml_edit::Datetime>() {
            Ok(_) => json!({ DATE: text }),
            Err(_) => text.into(),
        },
        Value::Array(list) => {
            // In a list of dates a new one is a date too.
            let dates = now
                .as_array()
                .filter(|now| now.iter().all(|v| date(v).is_some()));
            let like = |n: usize| dates.map_or_else(|| now.get(n), |dates| dates.first());
            let items = list.into_iter().enumerate();
            items.map(|(n, x)| text_as_dates(x, like(n))).collect()
        }
        Value::Object(map) => {
            let entries = map.into_iter().map(|(k, x)| {
                let x = text_as_dates(x, now.get(&k));
                (k, x)
            });
            entries.collect::<serde_json::Map<_, _>>().into()
        }
        other => other,
    }
}

/// The one key of the object a date in a TOML file reads as.
const DATE: &str = "$__toml_private_datetime";

/// A date in a TOML file, which reads as an object with this one key.
pub fn date(v: &Value) -> Option<&str> {
    let map = v.as_object().filter(|map| map.len() == 1)?;
    map.get(DATE)?.as_str()
}

fn toml_value(v: &Value, one_line: bool) -> Result<toml_edit::Value, Error> {
    if let Some(date) = date(v) {
        let date = date.parse::<toml_edit::Datetime>();
        return date
            .map(toml_edit::Value::from)
            .map_err(|e| Error::new(INVALID, format!("not a TOML date: {e}")));
    }
    Ok(match v {
        Value::Bool(b) => (*b).into(),
        Value::Number(n) if n.is_i64() => n.as_i64().unwrap_or_default().into(),
        Value::Number(n) => n.as_f64().unwrap_or_default().into(),
        // JSON's escapes are TOML's too.
        Value::String(s) if s.contains('\r') || one_line && s.contains('\n') => {
            let text = v.to_string().replace('\u{7f}', "\\u007f");
            text.parse()
                .map_err(|_| Error::new(INVALID, "not a text TOML can hold"))?
        }
        Value::String(s) => s.as_str().into(),
        Value::Array(a) => {
            let mut arr = toml_edit::Array::new();
            for x in a {
                arr.push(toml_value(x, one_line)?);
            }
            toml_edit::Value::Array(arr)
        }
        Value::Object(o) => {
            let mut t = toml_edit::InlineTable::new();
            for (k, x) in o {
                t.insert(k, toml_value(x, one_line)?);
            }
            toml_edit::Value::InlineTable(t)
        }
        Value::Null => return Err(Error::new(INVALID, "null is not a TOML value")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Codex 0.169 hashes a hook's canonical JSON: its event in snake
    /// case, its matcher, and its handler with the defaults filled in, keys
    /// sorted. The expected values were computed apart from this code, and
    /// the same computation matches the hashes Codex wrote for real hooks.
    #[test]
    fn hashes_a_hook_as_codex_does() {
        let session = json!({"type":"command","command":"~/bin/show-tasks --short","statusMessage":"Reading the tasks","additionalContextLimit":5000});
        let guard = json!({"type":"command","command":"~/bin/guard-shell","statusMessage":"Checking the command"});
        let a = trust_hash("SessionStart", Some("startup|resume"), &session).unwrap();
        let b = trust_hash("PreToolUse", None, &guard).unwrap();
        assert_eq!(
            a,
            "sha256:63fb9324c4587801027bb17cbb5da059bf912f856c51abdf7e2261ee6a705dc5"
        );
        assert_eq!(
            b,
            "sha256:a85d9941ae4978f0564bbcb80c43d190f3d7e0b292f79a59c75c986b27984d60"
        );
        assert_eq!(snake("PreToolUse"), "pre_tool_use");
        assert_eq!(
            state_key("/h/.codex/hooks.json", "SessionStart", 0, 1),
            "/h/.codex/hooks.json:session_start:0:1"
        );
    }
}
