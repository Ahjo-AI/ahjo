//! What Freehand reads, from the source of `freehand-ai` 0.1.5
//! (`session.py`, `hooks.py`, `mcp.py`, `cli.py`). What is `Observed` here
//! was seen in the first request that version sent from made-up homes and
//! projects to a server that only wrote it down (`freehand -p`).
//!
//! Its folder is `$FREEHAND_HOME`, or `~/.freehand`.
//!
//! Instructions: `AGENTS.md` in its folder; then, one file per folder from
//! the root of the Git repository (none: the folder alone) down to the
//! folder, `AGENTS.md`, or `CLAUDE.md` where there is no `AGENTS.md`. They
//! go into the first message, each cut at 40,000 characters. Nothing is
//! imported and nothing loads later.
//!
//! Skills: `skills` in its folder; then `.agents/skills` and
//! `.freehand/skills` at the root and in the folder, none between. Of two
//! with one name the later is used, even one its file keeps from the model.
//!
//! `config.json` in its folder is the only file for settings, hooks and
//! servers: neither a project nor an administrator has one.
//!
//! Trust is in that file too (`projects`), for exactly the root, or the
//! folder outside a repository. Without it the project's instructions and
//! skills are left out; hooks and servers do not ask for it.
//!
//! Slash commands (`commands/*.md`) are messages someone sends, and
//! `models.json` is a cache of what models can do: neither is shown.

use super::{
    Roots, ancestors, instruction, json_file, main_root, odd, shadow, shown, source, target,
};
use ahjo_harness_contract::shape::{
    Basis, Fact, Hook, HookAt, Instruction, Load, Mode, Origin, SeenSkill, Server, Setting, Shape,
    events,
};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The characters of an instruction file that go into the first message
/// (`context_block`).
const CUT: usize = 40_000;
/// The characters of a `SKILL.md` searched for its name and description,
/// and those of the description that are used (`skills`).
const FRONT: usize = 8_000;
const DESCRIPTION: usize = 500;
/// A hook's time limit in seconds, when it sets none and at most.
const TIMEOUT: u64 = 15;
const MOST_TIMEOUT: f64 = 120.;

/// The settings that reach a session (`USER_SETTINGS`), the program's own
/// pages' left out.
const SETTINGS: &[&str] = &[
    "provider",
    "gateway",
    "model",
    "reasoning_effort",
    "api_base",
    "auth",
    "api_key_env",
    "bash_timeout_s",
    "request_extra",
    "shell_environment_policy",
    "retry_budget_s",
    "request_max_retries",
    "stream_max_retries",
    "unbounded_connection_retries",
    "stream_idle_timeout_ms",
    "compaction",
    "progress_updates",
    "next_question",
    "send_reasoning",
    "context_window",
    "max_output_tokens",
    "model_options",
    "service_tier",
];

/// The version the rules here were checked with, as it gives it itself.
pub const CHECKED: &str = "0.1.5";
const SOURCE: &str = "freehand-ai 0.1.5, session.py";

/// What the user said of the project.
#[derive(Clone, Copy, PartialEq)]
enum Trust {
    Yes,
    No,
    /// Nothing: a terminal asks, `-p` goes on without.
    Open,
}

/// Freehand's own file, read.
struct Config {
    path: String,
    present: bool,
    value: Value,
}

impl Config {
    /// The file as a reason names it. One that is not there has no path a
    /// chat could be asked about.
    fn named(&self) -> &str {
        if self.present {
            &self.path
        } else {
            "config.json, which is not there"
        }
    }

    /// What a fact rests on: the file, or without one the program's source.
    fn from(&self) -> String {
        if self.present {
            self.path.clone()
        } else {
            SOURCE.into()
        }
    }

    fn text(&self, key: &str) -> Option<&str> {
        self.value[key].as_str().filter(|text| !text.is_empty())
    }
}

pub fn read(roots: &Roots, dir: &Path) -> Shape {
    let mut shape = Shape::default();
    let moved = roots.env.get("FREEHAND_HOME").filter(|d| !d.is_empty());
    let home = match moved {
        Some(dir) => PathBuf::from(dir),
        None => roots.home.dir.join(".freehand"),
    };
    // It goes by where the folder really is.
    let dir = dir.canonicalize().unwrap_or_else(|_| dir.to_owned());
    let root = repository(&dir);
    shape.root = root.as_deref().map(shown);

    let file = home.join("config.json");
    let value = json_file(&file, &mut shape.notes);
    let config = Config {
        path: shown(&file),
        present: file.is_file(),
        value: value.unwrap_or_default(),
    };
    if config.present && !config.value.is_object() {
        shape.notes.push(format!(
            "Freehand starts no session until {} holds a JSON object",
            config.path
        ));
    }
    shape.files = vec![source(&file, Origin::User, true)];

    let refused = root
        .as_deref()
        .and_then(|root| refusal(root, owner(&roots.home.dir)));
    shape.notes.extend(refused);

    let project = root.clone().unwrap_or_else(|| dir.clone());
    let trust = match config.value["projects"][shown(&project)].as_str() {
        Some("trusted") => Trust::Yes,
        Some("untrusted") => Trust::No,
        _ => Trust::Open,
    };
    shape.instructions = instructions(&home, &dir, &project, trust, &config, &mut shape.notes);
    shape.skills = skills(&home, &dir, &project, trust, &config, &mut shape.notes);
    shape.hooks = hooks(&config);
    shape.settings = settings(&config);
    shape.servers = servers(&config);
    shape.facts = facts(&config, &project, trust, moved);
    shape
}

/// The root of the Git repository `dir` is in, as `git rev-parse
/// --show-toplevel` finds it: a `.git` folder that is no repository is
/// passed by, a `.git` file that leads to none or to one without a work tree
/// ends the search, as a bare one does.
fn repository(dir: &Path) -> Option<PathBuf> {
    for d in dir.ancestors() {
        let git = d.join(".git");
        if git.is_file() {
            let text = super::reading::text(&git).ok()?;
            let to = d.join(text.trim().strip_prefix("gitdir:")?.trim());
            return (to.join("HEAD").is_file() && !bare(&to)).then(|| d.to_owned());
        }
        if git.join("HEAD").is_file() && git.join("objects").is_dir() && git.join("refs").is_dir() {
            return (!bare(&git)).then(|| d.to_owned());
        }
    }
    None
}

/// The folder a `.git` file at `root` leads to.
fn git_folder(root: &Path) -> Option<PathBuf> {
    let text = super::reading::text(&root.join(".git")).ok()?;
    Some(root.join(text.trim().strip_prefix("gitdir:")?.trim()))
}

/// The user who owns `at`, whom Git compares with the one who runs it.
#[cfg(unix)]
fn owner(at: &Path) -> Option<u32> {
    use std::os::unix::fs::MetadataExt;
    std::fs::metadata(at).ok().map(|meta| meta.uid())
}

#[cfg(not(unix))]
fn owner(_: &Path) -> Option<u32> {
    None
}

/// What to say of a repository at `root` with a part that is not `mine`. What
/// Freehand 0.1.5 does then was seen in a run where Git was told that the
/// owner is another.
fn refusal(root: &Path, mine: Option<u32>) -> Option<String> {
    let mut parts = vec![root.to_owned(), root.join(".git")];
    parts.extend(git_folder(root));
    let others = |part: &PathBuf| owner(part).is_some_and(|owner| Some(owner) != mine);
    parts.iter().any(others).then(|| format!(
        "{} belongs to another user. Unless safe.directory in Git's settings names it, Git refuses \
         it, and Freehand then takes the folder it starts in for one outside a repository: only \
         that folder's own files count, once it is trusted itself",
        shown(root)
    ))
}

/// Whether the Git repository `at` says it has no work tree. A worktree of
/// one has a `commondir` instead of a `config`.
fn bare(at: &Path) -> bool {
    let config = super::reading::text(&at.join("config")).unwrap_or_default();
    let (mut core, mut bare) = (false, false);
    for line in config.lines() {
        let line = line.split(['#', ';']).next().unwrap_or_default().trim();
        if line.starts_with('[') {
            core = line.eq_ignore_ascii_case("[core]");
            continue;
        }
        let (key, on) = line.split_once('=').unwrap_or((line, "true"));
        if core && key.trim().eq_ignore_ascii_case("bare") {
            let on = on.trim().trim_matches('"').to_lowercase();
            bare = ["true", "yes", "on", "1"].contains(&&*on);
        }
    }
    bare
}

/// How a thing of the project's stands: when it loads, the modes that holds
/// in, and why.
fn standing(trust: Trust, config: &Config) -> (Load, Vec<Mode>, Option<String>) {
    match trust {
        Trust::Yes => (Load::Start, vec![], None),
        Trust::No => (
            Load::Off,
            vec![],
            Some(format!("the project is untrusted in {}", config.named())),
        ),
        Trust::Open => (
            Load::Off,
            vec![Mode::Headless],
            Some(format!(
                "the project is not yet trusted in {}",
                config.named()
            )),
        ),
    }
}

fn instructions(
    home: &Path,
    dir: &Path,
    project: &Path,
    trust: Trust,
    config: &Config,
    notes: &mut Vec<String>,
) -> Vec<Instruction> {
    let mut out: Vec<Instruction> = vec![];
    let mut add = |path: &Path, origin, (load, modes, why): (Load, Vec<Mode>, Option<String>)| {
        let Some(mut i) = instruction(path, origin, load) else {
            return;
        };
        i.basis = Some(Basis::Observed);
        i.modes = modes;
        i.why = why;
        match super::reading::bytes(path) {
            Ok(bytes) if load == Load::Start => {
                let text = String::from_utf8_lossy(&bytes).replace("\r\n", "\n");
                if text.chars().count() > CUT {
                    i.why = Some("cut after 40,000 characters".into());
                }
            }
            Ok(_) => {}
            Err(_) => {
                notes.push(super::unread(path, "text"));
                i.basis = Some(Basis::Unknown);
                i.why = Some("this node cannot read it".into());
            }
        }
        out.push(i);
    };
    add(
        &home.join("AGENTS.md"),
        Origin::User,
        (Load::Start, vec![], None),
    );
    let mut passed: Vec<String> = vec![];
    let inside = ancestors(dir)
        .into_iter()
        .filter(|d| d.starts_with(project));
    for d in inside {
        let (first, second) = (d.join("AGENTS.md"), d.join("CLAUDE.md"));
        passed.extend([&first, &second].into_iter().filter_map(|file| odd(file)));
        if !first.is_file() {
            add(&second, Origin::Project, standing(trust, config));
            continue;
        }
        add(&first, Origin::Project, standing(trust, config));
        // Often one is a link to the other: that is one file.
        if first.canonicalize().ok() != second.canonicalize().ok() {
            let why = format!("{} is read instead", shown(&first));
            add(&second, Origin::Project, (Load::Off, vec![], Some(why)));
        }
    }
    notes.extend(passed);
    out
}

/// The `key: value` lines between the two `---` that open a `SKILL.md`, as
/// `front_matter` in `session.py` takes them: an indented line goes on with
/// the value before it.
fn front_matter(text: &str) -> BTreeMap<String, String> {
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    // What ends a line for Python.
    let ends = |c| matches!(c, '\n'..='\r' | '\x1c'..='\x1e' | '\u{85}' | '\u{2028}' | '\u{2029}');
    let mut lines = text.split(ends);
    if lines.next().map(str::trim) != Some("---") {
        return out;
    }
    let mut last: Option<String> = None;
    for line in lines.take_while(|line| line.trim() != "---") {
        if line.starts_with([' ', '\t'])
            && let Some(value) = last.as_ref().and_then(|key| out.get_mut(key))
        {
            *value = format!("{value} {}", line.trim()).trim().to_owned();
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if key.is_empty() || key.starts_with('#') {
            continue;
        }
        let value = match value {
            ">" | "|" | ">-" | "|-" => "",
            other => other.trim_matches(['"', '\'']),
        };
        out.insert(key.to_owned(), value.to_owned());
        last = Some(key.to_owned());
    }
    out
}

/// The skills right under `folder`, by path. One without a name or a
/// description counts too, by its folder's name.
fn skills_in(folder: &Path, origin: Origin, notes: &mut Vec<String>) -> Vec<SeenSkill> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return vec![];
    };
    let mut out: Vec<SeenSkill> = entries
        .flatten()
        .filter_map(|entry| {
            let file = entry.path().join("SKILL.md");
            let bytes = file.exists().then(|| super::reading::bytes(&file))?;
            let Ok(bytes) = bytes else {
                notes.push(super::unread(&file, "text"));
                return None;
            };
            let text: String = String::from_utf8_lossy(&bytes)
                .chars()
                .take(FRONT)
                .collect();
            let front = front_matter(&text);
            let own = |key: &str| front.get(key).filter(|value| !value.is_empty());
            let kept = own("disable-model-invocation").is_some_and(|value| {
                ["true", "yes", "1"].contains(&value.trim().to_lowercase().as_str())
            });
            let words: Vec<&str> = own("description")
                .map(|text| text.split_whitespace().collect())
                .unwrap_or_default();
            Some(SeenSkill {
                name: own("name")
                    .cloned()
                    .unwrap_or_else(|| entry.file_name().to_string_lossy().into_owned()),
                description: words.join(" ").chars().take(DESCRIPTION).collect(),
                path: shown(&file),
                target: target(&entry.path()).map(|path| shown(&path)),
                origin,
                load: if kept { Load::Off } else { Load::Start },
                why: kept.then(|| "only when asked for by name".into()),
                basis: Some(Basis::Observed),
                modes: vec![],
            })
        })
        .collect();
    // Folder by folder, as Python sorts paths: `web` before `web.bak`.
    out.sort_by(|a, b| Path::new(&a.path).cmp(Path::new(&b.path)));
    out
}

/// Every skill, the one that is used before those of its name that are not.
fn skills(
    home: &Path,
    dir: &Path,
    project: &Path,
    trust: Trust,
    config: &Config,
    notes: &mut Vec<String>,
) -> Vec<SeenSkill> {
    let mut theirs = vec![];
    let mut bases = vec![project];
    if dir != project {
        bases.push(dir);
    }
    for base in bases {
        for folder in [".agents/skills", ".freehand/skills"] {
            theirs.extend(skills_in(&base.join(folder), Origin::Project, notes));
        }
    }
    let mut out = skills_in(&home.join("skills"), Origin::User, notes);
    if trust == Trust::Yes {
        out.append(&mut theirs);
    }
    out.reverse();
    // In the home folder the user's own are the project's as well.
    let mut seen = BTreeSet::new();
    out.retain(|skill| seen.insert(skill.path.clone()));
    shadow(&mut out);
    // Left out, they take no name from the user's own.
    theirs.reverse();
    theirs.retain(|skill| seen.insert(skill.path.clone()));
    for skill in &mut theirs {
        (skill.load, skill.modes, skill.why) = standing(trust, config);
    }
    out.append(&mut theirs);
    out
}

fn hooks(config: &Config) -> Vec<Hook> {
    let known = events("freehand");
    let Some(map) = config.value["hooks"].as_object() else {
        return vec![];
    };
    let mut names: Vec<&String> = map.keys().collect();
    let place = |name: &String| known.iter().position(|event| event == name);
    names.sort_by_key(|name| (place(name).unwrap_or(known.len()), *name));
    let mut out = vec![];
    for event in names {
        let one = std::slice::from_ref(&map[event]);
        let entries = match &map[event] {
            Value::Array(list) => list.as_slice(),
            _ => one,
        };
        let runs = known.contains(&event.as_str());
        for (index, entry) in entries.iter().enumerate() {
            let command = entry.as_str().or_else(|| entry["command"].as_str());
            let command = command.unwrap_or_default().trim();
            let limit = match &entry["timeout_s"] {
                Value::String(text) => text.trim().parse().ok(),
                other => other.as_f64(),
            };
            // `-p` never says that a turn is over.
            let turn = event == "post_turn";
            out.push(Hook {
                event: event.clone(),
                kind: "command".into(),
                run: command.into(),
                timeout: Some(limit.map_or(TIMEOUT, |s: f64| s.clamp(1., MOST_TIMEOUT) as u64)),
                file: config.path.clone(),
                origin: Origin::User,
                on: runs && !command.is_empty(),
                note: if !runs {
                    Some("Freehand has no such event".into())
                } else {
                    command
                        .is_empty()
                        .then(|| "no command, so nothing runs".into())
                },
                at: HookAt {
                    event: event.clone(),
                    index,
                    ..HookAt::default()
                },
                basis: Some(if turn {
                    Basis::Inferred
                } else {
                    Basis::Observed
                }),
                modes: if turn && runs {
                    vec![Mode::Interactive, Mode::Relay]
                } else {
                    vec![]
                },
                ..Hook::default()
            });
        }
    }
    out
}

/// The model a new session takes, and the reason where the file does not
/// name it. The names are `DEFAULT_MODELS`.
fn model(config: &Config) -> (Option<&str>, Option<&'static str>) {
    let own = "Freehand's own choice, where config.json names none";
    let provider = config.text("provider").unwrap_or("openai-responses");
    match (config.text("model"), provider) {
        (Some(model), _) => (Some(model), None),
        _ if gateway(config) => (Some("gpt-6.1-sol"), Some(own)),
        (None, "openai-responses") => (Some("gpt-6.1-sol"), Some(own)),
        (None, "anthropic") => (Some("claude-opus-5-5"), Some(own)),
        (None, "copilot") => (Some("auto"), Some(own)),
        (None, _) => (None, Some("this provider has no model of its own")),
    }
}

/// One service for every model, whose address and key go before the rest.
fn gateway(config: &Config) -> bool {
    config.value["gateway"]["api_base"]
        .as_str()
        .is_some_and(|base| !base.is_empty())
}

fn settings(config: &Config) -> Vec<Setting> {
    let Some(map) = config.value.as_object() else {
        return vec![];
    };
    let model = model(config).0.unwrap_or_default();
    let options = &config.value["model_options"];
    let mut out = vec![];
    let mut add = |key: String, value: &Value, why: Option<String>| {
        out.push(Setting {
            key,
            value: value.clone(),
            file: config.path.clone(),
            origin: Origin::User,
            why,
            basis: Some(Basis::Inferred),
            ..Setting::default()
        });
    };
    for key in SETTINGS {
        let Some(value) = map.get(*key) else {
            continue;
        };
        if *key == "model_options" {
            for (named, value) in value.as_object().into_iter().flatten() {
                let other = named != model;
                let why = other.then(|| format!("only with the model {named}"));
                add(format!("{key}.{named}"), value, why);
            }
            continue;
        }
        let of_model = !options[model][*key].is_null();
        let of_gateway =
            gateway(config) && ["provider", "api_base", "auth", "api_key_env"].contains(key);
        let why = if of_model && !["provider", "gateway", "model"].contains(key) {
            Some(format!("model_options sets it for {model}"))
        } else {
            of_gateway.then(|| "the gateway sets it".into())
        };
        match value.as_object() {
            Some(inner) if !inner.is_empty() => {
                for (k, x) in inner {
                    add(format!("{key}.{k}"), x, why.clone());
                }
            }
            _ => add((*key).into(), value, why),
        }
    }
    out
}

fn servers(config: &Config) -> Vec<Server> {
    // Anything but nothing counts, a list too, whether or not it starts.
    let said = |v: &Value| match v {
        Value::Null | Value::Bool(false) => false,
        Value::String(text) => !text.is_empty(),
        Value::Array(list) => !list.is_empty(),
        Value::Object(map) => !map.is_empty(),
        Value::Number(n) => n.as_f64() != Some(0.),
        Value::Bool(true) => true,
    };
    let map = config.value["mcp_servers"].as_object();
    map.into_iter()
        .flatten()
        .map(|(name, v)| {
            let on = said(&v["command"]) || said(&v["url"]);
            Server {
                name: name.clone(),
                run: super::claude::server_run(v),
                file: config.path.clone(),
                origin: Origin::User,
                on,
                why: if !on {
                    Some("it has neither a command nor a url".into())
                } else if v["command"].is_array() {
                    Some(
                        "the model is told of it, but its command is a list, which Freehand takes \
                         for the name of one program"
                            .into(),
                    )
                } else {
                    None
                },
                basis: Some(Basis::Observed),
                modes: vec![],
            }
        })
        .collect()
}

fn facts(config: &Config, project: &Path, trust: Trust, moved: Option<&String>) -> Vec<Fact> {
    let fact = |about: &str, value: Option<&str>, basis, from: &str, why: &str| Fact {
        about: about.into(),
        value: value.map(str::to_owned),
        basis,
        from: from.into(),
        why: (!why.is_empty()).then(|| why.to_owned()),
        modes: vec![],
    };
    let from = config.from();
    let mut out = vec![];
    let (model, why) = model(config);
    out.push(fact(
        "model",
        model,
        if config.text("model").is_some() {
            Basis::Observed
        } else {
            Basis::Inferred
        },
        &from,
        why.unwrap_or_default(),
    ));
    let of_model = &config.value["model_options"][model.unwrap_or_default()]["reasoning_effort"];
    if let Some(effort) = of_model.as_str().or(config.text("reasoning_effort")) {
        out.push(fact(
            "effort",
            Some(effort),
            Basis::Inferred,
            &from,
            "Freehand sends the nearest level that the model offers, the default's for a word it \
             does not know, and nothing where it does not know that the model takes one",
        ));
    }
    let whole = "for exactly this folder; one above it does not count";
    let main = main_root(project);
    out.push(match trust {
        Trust::Yes => fact("trust", Some("trusted"), Basis::Observed, &from, whole),
        Trust::No => fact("trust", Some("untrusted"), Basis::Observed, &from, whole),
        Trust::Open => fact(
            "trust",
            Some("not decided"),
            Basis::Observed,
            &from,
            if main == project {
                whole
            } else {
                "for exactly this folder; that of the main checkout does not count"
            },
        ),
    });
    if trust == Trust::Open {
        let asks = "it asks at the start; after a yes the project's instructions and skills load, \
                    and its skills go before the user's of the same name";
        let mut asked = fact(
            "trust",
            None,
            Basis::Inferred,
            "freehand-ai 0.1.5, cli.py",
            asks,
        );
        asked.modes = vec![Mode::Interactive];
        out.push(asked);
        let answered = "a relay's seat answers yes to the question, so the project's instructions \
                        and skills load";
        let mut seat = fact(
            "trust",
            Some("trusted"),
            Basis::Inferred,
            "Ahjo's relays",
            answered,
        );
        seat.modes = vec![Mode::Relay];
        out.push(seat);
    }
    out.push(fact(
        "mcp",
        Some("through the shell"),
        Basis::Observed,
        "freehand-ai 0.1.5, mcp.py",
        "servers are no tools of the model: its first message names them, and it calls \
         `freehand mcp` from bash",
    ));
    if let Some(moved) = moved {
        out.push(fact(
            "override",
            Some(moved),
            Basis::Inferred,
            "FREEHAND_HOME",
            "this node's own; an agent in a terminal has its shell's",
        ));
    }
    out.push(fact(
        "override",
        None,
        Basis::Unknown,
        "freehand-ai 0.1.5, cli.py",
        "what the command line says (the model, its effort, the provider and its address) goes \
         before the file, and a session that is continued keeps what it started with",
    ));
    out.push(fact(
        "mode",
        None,
        Basis::Unknown,
        "freehand-ai 0.1.5, server.py and acp.py",
        "sessions in its web pages and those another program starts (`freehand acp`) were not \
         run; the second can add servers of its own",
    ));
    out
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_repository_of_another_user_is_said_to_be_one() {
        let root = std::env::temp_dir().join(format!("ahjo-owner-{}", std::process::id()));
        std::fs::create_dir_all(root.join(".git")).unwrap();
        let mine = owner(&root);
        assert_eq!(refusal(&root, mine), None);
        let other = refusal(&root, mine.map(|id| id + 1)).unwrap();
        assert!(other.contains(&shown(&root)) && other.contains("safe.directory"));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
