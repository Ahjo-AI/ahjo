//! Typed commands for reading and editing harness configuration.

use super::{Roots, checked, edit};
use ahjo_core::{Error, TypedCommand};
use ahjo_files_contract::commands::{FileList, FileStat};
use ahjo_harness_contract::FAILED;
use ahjo_harness_contract::commands::{
    AtNode, CreateHook, DeleteHook, EditHook, EditSetting, FoundSkill, HookEdited, ReadFile,
    ReadSkill, SearchSkills, ShowShape, SkillRead, SkillsFound, SwitchHook,
};
use ahjo_harness_contract::shape::{
    HookAt, HookChange, HookEdit, HookSpec, HookWas, INVALID, Instruction, Load, NOT_FOUND, STALE,
    SeenSkill, SettingEdit, Shape, Write,
};
use ahjo_node_kit::mcp::{self, Commands};
use ahjo_node_kit::{Command, Effect};
use axum::http::StatusCode;
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;

/// Runs `work` off the async threads: it reads and writes files.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    mcp::blocking(work)
        .await
        .map_err(|e| Error::new(FAILED, e.to_string()))?
}

fn failure_status(error: &Error) -> Option<StatusCode> {
    Some(match error.code.as_str() {
        NOT_FOUND => StatusCode::NOT_FOUND,
        STALE => StatusCode::CONFLICT,
        INVALID | FAILED => StatusCode::BAD_REQUEST,
        _ => return None,
    })
}

pub fn commands(roots: Option<Arc<Roots>>, node: String, files: Commands) -> Vec<Command> {
    let cx = CommandContext { roots, node, files };
    let [skill_search, skill_read] = cx.skills();
    vec![
        cx.shape(),
        cx.on_path(
            Effect::Reads,
            |_, a: &ReadFile| vec![a.path.clone()],
            |r, a: ReadFile| edit::read_text(r, &a.path),
        ),
        skill_search,
        skill_read,
        cx.on_path(
            Effect::Destroys,
            |_, a: &Write| vec![a.path.clone()],
            |r, a: Write| edit::write_text(r, &a),
        ),
        cx.on_path(
            Effect::Writes,
            |r, a: &CreateHook| hook_files(r, &a.harness, &a.file),
            |r, a: CreateHook| {
                change_hook(
                    r,
                    a.harness,
                    a.file,
                    HookChange::Add {
                        hook: HookSpec {
                            event: a.event,
                            matcher: a.matcher,
                            command: Some(a.command),
                            timeout: a.timeout,
                        },
                    },
                )
            },
        ),
        cx.on_path(
            Effect::Sets,
            |r, a: &EditHook| hook_files(r, &a.harness, &a.file),
            |r, a: EditHook| {
                change_hook(
                    r,
                    a.harness,
                    a.file,
                    HookChange::Set {
                        at: HookAt {
                            event: a.event.clone(),
                            group: a.group,
                            index: a.index,
                            parked: a.parked.unwrap_or_default(),
                            name: None,
                        },
                        was: HookWas {
                            run: a.was,
                            matcher: a.matcher,
                        },
                        hook: HookSpec {
                            event: a.new_event.unwrap_or(a.event),
                            matcher: a.new_matcher,
                            command: a.new_command,
                            timeout: a.new_timeout,
                        },
                    },
                )
            },
        ),
        cx.on_path(
            Effect::Destroys,
            |r, a: &DeleteHook| hook_files(r, &a.harness, &a.file),
            |r, a: DeleteHook| {
                change_hook(
                    r,
                    a.harness,
                    a.file,
                    HookChange::Remove {
                        at: HookAt {
                            event: a.event,
                            group: a.group,
                            index: a.index,
                            parked: a.parked.unwrap_or_default(),
                            name: None,
                        },
                        was: HookWas {
                            run: a.was,
                            matcher: a.matcher,
                        },
                    },
                )
            },
        ),
        cx.on_path(
            Effect::Sets,
            |r, a: &SwitchHook| {
                let mut files = hook_files(r, &a.harness, &a.file);
                // Codex's switch is in a file of its own. Where that is not
                // there yet, this makes it in its folder.
                if files.len() == 1 && is_codex(&a.harness) {
                    let switches = super::codex::switches(r);
                    let there = switches.ancestors().find(|p| p.exists());
                    files.extend(there.map(super::shown));
                }
                files
            },
            |r, a: SwitchHook| {
                change_hook(
                    r,
                    a.harness,
                    a.file,
                    HookChange::Switch {
                        at: HookAt {
                            event: a.event,
                            group: a.group,
                            index: a.index,
                            parked: a.parked.unwrap_or_default(),
                            name: None,
                        },
                        was: HookWas {
                            run: a.was,
                            matcher: a.matcher,
                        },
                        on: a.on,
                    },
                )
            },
        ),
        cx.on_path(
            Effect::Sets,
            |_, a: &EditSetting| vec![a.file.clone()],
            |r, a: EditSetting| {
                let value = if a.unset.unwrap_or_default() {
                    Value::Null
                } else {
                    let value = a
                        .value
                        .ok_or_else(|| Error::new(INVALID, "value is required, or unset"))?;
                    match value {
                        Value::String(text) => {
                            serde_json::from_str(&text).unwrap_or(Value::String(text))
                        }
                        other => other,
                    }
                };
                edit::setting_edit(
                    r,
                    &SettingEdit {
                        harness: a.harness,
                        file: a.file,
                        key: a.key,
                        value,
                    },
                )
            },
        ),
    ]
}

/// The files a change to a hook in `file` writes.
fn hook_files(roots: &Roots, harness: &str, file: &str) -> Vec<String> {
    let mut files = vec![file.to_owned()];
    let switches = super::codex::switches(roots);
    if is_codex(harness) && switches.exists() {
        files.push(super::shown(&switches));
    }
    files
}

fn is_codex(harness: &str) -> bool {
    super::known(harness).is_ok_and(|h| h.id == "codex")
}

fn change_hook(
    roots: &Roots,
    harness: String,
    file: String,
    change: HookChange,
) -> Result<HookEdited, Error> {
    edit::hook_edit(
        roots,
        &HookEdit {
            harness,
            file,
            change,
        },
    )
}

struct CommandContext {
    roots: Option<Arc<Roots>>,
    node: String,
    /// The node's commands, to ask Files what a chat may reach.
    files: Commands,
}

/// Through the connectors' door, a harness file is read or written only
/// where Files would serve it to that call: under its roots and not
/// withheld from connectors (`[files] withheld_from_connectors`). The
/// harness itself takes any full path, so without this a chat would read
/// what Files keeps from it (ahjo-insq). Asked of Files as `file_stat`,
/// which runs as part of this call; a file not there yet is refused too.
async fn served_to_this_call(files: &Commands, roots: &Roots, written: &str) -> Result<(), Error> {
    if !mcp::through_connectors() {
        return Ok(());
    }
    // A folder (harness_show_shape) or a file: either is a full path or `~`.
    let path = super::folder(&roots.home, written)
        .or_else(|_| edit::path(roots, written))?
        .to_string_lossy()
        .into_owned();
    let stated = files
        .call(
            "harness",
            &FileStat {
                paths: vec![path.clone()],
            },
        )
        .await?;
    if !matches!(stated.times.first(), Some(Some(_))) {
        // Files says why.
        let list = FileList {
            path: Some(path),
            ..Default::default()
        };
        files.call("harness", &list).await?;
    }
    Ok(())
}

impl CommandContext {
    /// The command `C` names: `work` on the node's roots, its answer stamped
    /// with the node. Refused to a chat where Files would not serve it one of
    /// the files `named` gives ([`served_to_this_call`]).
    fn on_path<C, O>(
        &self,
        effect: Effect,
        named: fn(&Roots, &C) -> Vec<String>,
        work: fn(&Roots, C) -> Result<O, Error>,
    ) -> Command
    where
        C: TypedCommand<Output = AtNode<O>> + JsonSchema + Send + 'static,
        O: Serialize + JsonSchema + Send + 'static,
    {
        let (roots, node, files) = (self.roots.clone(), self.node.clone(), self.files.clone());
        Command::for_request(effect, move |input: C| {
            let (roots, node, files) = (roots.clone(), node.clone(), files.clone());
            async move {
                let roots =
                    roots.ok_or_else(|| Error::new(FAILED, "this node has no home folder"))?;
                for file in named(&roots, &input) {
                    served_to_this_call(&files, &roots, &file).await?;
                }
                let result = blocking(move || work(&roots, input)).await?;
                Ok(AtNode { result, node })
            }
        })
        .with_error_status(failure_status)
    }
}

impl CommandContext {
    /// `harness_show_shape`: what shapes an agent in the folder, and for a
    /// chat only what comes from files served to chats.
    fn shape(&self) -> Command {
        let (roots, node, files) = (self.roots.clone(), self.node.clone(), self.files.clone());
        let versions = Arc::new(checked::Versions::default());
        Command::for_request(Effect::Reads, move |input: ShowShape| {
            let (roots, node, files) = (roots.clone(), node.clone(), files.clone());
            let versions = versions.clone();
            async move {
                let roots =
                    roots.ok_or_else(|| Error::new(FAILED, "this node has no home folder"))?;
                served_to_this_call(&files, &roots, &input.dir).await?;
                let named = input.harness.unwrap_or_else(|| "claude".into());
                let at = roots.clone();
                let mut result = blocking(move || super::read(&at, &input.dir, &named)).await?;
                if let Some(installed) = versions.installed(&roots.home, &result.harness).await {
                    checked::tell(&mut result, &installed);
                }
                let from = sources(&mut result);
                let kept = served(&files, from.clone()).await?;
                let withheld = from
                    .into_iter()
                    .zip(kept)
                    .filter_map(|(path, kept)| (!kept).then_some(path))
                    .collect();
                leave_out(&mut result, &withheld);
                Ok(AtNode { result, node })
            }
        })
        .with_error_status(failure_status)
    }

    /// `skill_search` and `skill_read`: the skills an agent in the folder
    /// gets, and for a chat only those whose files are served to chats.
    fn skills(&self) -> [Command; 2] {
        let (roots, node, files) = (self.roots.clone(), self.node.clone(), self.files.clone());
        let search = {
            let (roots, node, files) = (roots.clone(), node.clone(), files.clone());
            Command::for_request(Effect::Reads, move |input: SearchSkills| {
                let (roots, node, files) = (roots.clone(), node.clone(), files.clone());
                async move {
                    let skills = served_skills(&files, roots, &input.dir, &input.harness).await?;
                    let result = search_skills(skills, input.query.as_deref());
                    Ok(AtNode { result, node })
                }
            })
            .with_error_status(failure_status)
        };
        let read = Command::for_request(Effect::Reads, move |input: ReadSkill| {
            let (roots, node, files) = (roots.clone(), node.clone(), files.clone());
            async move {
                let skills =
                    served_skills(&files, roots.clone(), &input.dir, &input.harness).await?;
                let skill = pick(skills, &input)?;
                let roots =
                    roots.ok_or_else(|| Error::new(FAILED, "this node has no home folder"))?;
                let mut result = blocking(move || read_skill(&roots, skill)).await?;
                let served = served(&files, result.files.clone()).await?;
                let mut served = served.into_iter();
                result.files.retain(|_| served.next().unwrap_or(false));
                Ok(AtNode { result, node })
            }
        })
        .with_error_status(failure_status);
        [search, read]
    }
}

/// What is said about the parts of `shape`: why one is as it is.
fn said(shape: &mut Shape) -> impl Iterator<Item = &mut Option<String>> {
    let instructions = shape.instructions.iter_mut().map(|i| &mut i.why);
    let skills = shape.skills.iter_mut().map(|s| &mut s.why);
    let hooks = shape.hooks.iter_mut().map(|h| &mut h.note);
    let settings = shape.settings.iter_mut().map(|s| &mut s.why);
    let servers = shape.servers.iter_mut().map(|s| &mut s.why);
    let facts = shape.facts.iter_mut().map(|f| &mut f.why);
    let first = instructions.chain(skills).chain(hooks);
    first.chain(settings).chain(servers).chain(facts)
}

/// The files on this machine that what `shape` holds comes from or names.
fn sources(shape: &mut Shape) -> Vec<String> {
    let whys: Vec<String> = said(shape).filter_map(|why| why.clone()).collect();
    let mut out = BTreeSet::new();
    out.extend(shape.instructions.iter().map(|i| &i.path));
    out.extend(shape.skills.iter().map(|s| &s.path));
    out.extend(shape.hooks.iter().map(|h| &h.file));
    out.extend(shape.settings.iter().map(|s| &s.file));
    out.extend(shape.servers.iter().map(|s| &s.file));
    out.extend(shape.facts.iter().map(|f| &f.from));
    out.extend(shape.files.iter().filter(|f| f.present).map(|f| &f.path));
    out.extend(shape.instructions.iter().filter_map(|i| i.from.as_ref()));
    // Where a link leads.
    out.extend(shape.instructions.iter().filter_map(|i| i.target.as_ref()));
    out.extend(shape.skills.iter().filter_map(|s| s.target.as_ref()));
    let words = shape.notes.iter().chain(&whys);
    out.into_iter()
        .map(String::as_str)
        .chain(words.flat_map(|words| super::noted(words)))
        .filter(|path| Path::new(path).is_absolute())
        .map(str::to_owned)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

/// Takes what comes from the `withheld` files out of `shape`, and their
/// names out of what is said about the rest.
fn leave_out(shape: &mut Shape, withheld: &BTreeSet<String>) {
    if withheld.is_empty() {
        return;
    }
    fn keep<T>(of: &mut Vec<T>, kept: impl Fn(&T) -> bool) -> usize {
        let before = of.len();
        of.retain(kept);
        before - of.len()
    }
    let gone = |path: &String| withheld.contains(path);
    let leads_away = |target: &Option<String>| target.as_ref().is_some_and(gone);
    let left_out = keep_instructions(&mut shape.instructions, withheld)
        + keep(&mut shape.skills, |s| {
            !gone(&s.path) && !leads_away(&s.target)
        })
        + keep(&mut shape.hooks, |h| !gone(&h.file))
        + keep(&mut shape.settings, |s| !gone(&s.file))
        + keep(&mut shape.servers, |s| !gone(&s.file))
        + keep(&mut shape.facts, |f| !gone(&f.from));
    shape.files.retain(|f| !gone(&f.path));
    let named = |text: &str| withheld.iter().any(|path| text.contains(path.as_str()));
    shape.notes.retain(|note| !named(note));
    for text in said(shape) {
        if text.as_deref().is_some_and(named) {
            *text = Some("by a file that is not served to a chat".into());
        }
    }
    shape.notes.push(format!(
        "Files that are not served to a chat shape this agent too; {left_out} of its parts are left out here"
    ));
}

/// Takes out the `withheld` instruction files, those only they bring in, and
/// so on down. Returns how many. A file that two import is told of the first
/// alone, so it goes with that one.
fn keep_instructions(of: &mut Vec<Instruction>, withheld: &BTreeSet<String>) -> usize {
    let before = of.len();
    let mut lost = withheld.clone();
    loop {
        let (out, kept): (Vec<_>, Vec<_>) = std::mem::take(of).into_iter().partition(|i| {
            [Some(&i.path), i.target.as_ref()]
                .into_iter()
                .flatten()
                .any(|path| withheld.contains(path))
                || i.from.as_ref().is_some_and(|from| lost.contains(from))
        });
        *of = kept;
        if out.is_empty() {
            return before - of.len();
        }
        // One that is also read in its own right still brings in its own.
        let gone = out.into_iter().map(|i| i.path);
        lost.extend(gone.filter(|path| !of.iter().any(|i| &i.path == path)));
    }
}

/// Which of `paths` a chat may see; all of them outside a connector call.
async fn served(files: &Commands, paths: Vec<String>) -> Result<Vec<bool>, Error> {
    if !mcp::through_connectors() || paths.is_empty() {
        return Ok(vec![true; paths.len()]);
    }
    let stated = files.call("harness", &FileStat { paths }).await?;
    Ok(stated.times.iter().map(Option::is_some).collect())
}

/// The skills an agent in the folder gets (not those the harness keeps
/// out: excluded, switched off, shadowed), less those not served to a chat.
async fn served_skills(
    files: &Commands,
    roots: Option<Arc<Roots>>,
    dir: &str,
    harness: &Option<String>,
) -> Result<Vec<SeenSkill>, Error> {
    let roots = roots.ok_or_else(|| Error::new(FAILED, "this node has no home folder"))?;
    served_to_this_call(files, &roots, dir).await?;
    let (dir, harness) = (dir.to_owned(), harness.clone().unwrap_or("claude".into()));
    let (skills, paths) = blocking(move || {
        let shape = super::read(&roots, &dir, &harness)?;
        let skills: Vec<SeenSkill> = shape
            .skills
            .into_iter()
            .filter(|s| s.load != Load::Off)
            .collect();
        let paths = skills
            .iter()
            .map(|s| edit::path(&roots, &s.path).map(|p| p.to_string_lossy().into_owned()))
            .collect::<Result<Vec<_>, Error>>()?;
        Ok::<_, Error>((skills, paths))
    })
    .await?;
    let mut served = served(files, paths).await?.into_iter();
    Ok(skills
        .into_iter()
        .filter(|_| served.next().unwrap_or(false))
        .collect())
}

/// Whether `query` holds the whole of a skill's name, as one word or with its
/// parts apart ("wrap up" for `wrap-up`). A longer name around it is another's.
fn holds_name(query: &str, name: &str) -> bool {
    let parts = |text: &str| -> Vec<String> {
        text.to_lowercase()
            .split(|c: char| !c.is_alphanumeric())
            .filter(|part| !part.is_empty())
            .map(str::to_owned)
            .collect()
    };
    let name = parts(name);
    let words: Vec<_> = query.split_whitespace().map(parts).collect();
    let from = |at: usize| (at + 1..=words.len()).any(|to| words[at..to].concat() == name);
    !name.is_empty() && (0..words.len()).any(from)
}

/// The skills that `query` finds, the best first. One that waits to be asked
/// for by name comes only by its whole name, and says so: a chat that looks
/// for a word would follow what the user kept for themselves.
fn search_skills(skills: Vec<SeenSkill>, query: Option<&str>) -> SkillsFound {
    let words: Vec<String> = query
        .unwrap_or_default()
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    let mut found: Vec<(usize, FoundSkill)> = skills
        .into_iter()
        .filter_map(|s| {
            let (name, about) = (s.name.to_lowercase(), s.description.to_lowercase());
            let score = words
                .iter()
                .map(|w| {
                    3 * usize::from(name.contains(w.as_str()))
                        + usize::from(about.contains(w.as_str()))
                })
                .sum::<usize>();
            let waits = super::waits(&s);
            let found = match waits {
                true => holds_name(query.unwrap_or_default(), &s.name),
                false => words.is_empty() || score > 0,
            };
            found.then_some((
                score,
                FoundSkill {
                    name: s.name,
                    description: s.description,
                    when: waits.then(|| "only when the user asks for it by name".to_owned()),
                },
            ))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    SkillsFound {
        skills: found.into_iter().map(|(_, s)| s).collect(),
    }
}

fn pick(skills: Vec<SeenSkill>, args: &ReadSkill) -> Result<SeenSkill, Error> {
    let mut named: Vec<SeenSkill> = skills.into_iter().filter(|s| s.name == args.name).collect();
    match named.len() {
        1 => Ok(named.remove(0)),
        0 => Err(Error::new(
            NOT_FOUND,
            format!(
                "no skill {} for an agent in {}: skill_search lists them",
                args.name, args.dir
            ),
        )),
        n => Err(Error::new(
            INVALID,
            format!(
                "{n} skills are called {} here: {}; read the one you mean with harness_read",
                args.name,
                named
                    .iter()
                    .map(|s| s.path.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

/// A skill's SKILL.md and the paths of its other files.
fn read_skill(roots: &Roots, skill: SeenSkill) -> Result<SkillRead, Error> {
    let text = edit::read_text(roots, &skill.path)?;
    let folder = std::path::Path::new(&text.path)
        .parent()
        .map(std::path::Path::to_path_buf)
        .unwrap_or_default();
    let mut files = Vec::new();
    let mut walk = vec![folder.clone()];
    while let Some(at) = walk.pop() {
        let Ok(entries) = std::fs::read_dir(&at) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_name().to_string_lossy().starts_with('.') {
                continue;
            }
            if path.is_dir() {
                walk.push(path);
            } else if path != folder.join("SKILL.md") && files.len() < 200 {
                files.push(path.to_string_lossy().into_owned());
            }
        }
    }
    files.sort();
    Ok(SkillRead {
        name: skill.name,
        path: text.path,
        text: text.text,
        files,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ahjo_harness_contract::shape::{Fact, Hook, Server, Setting};

    #[test]
    fn a_skill_that_waits_for_its_name_is_found_by_the_whole_of_it() {
        let skill = |name: &str, (load, why): (Load, Option<String>)| SeenSkill {
            name: name.into(),
            description: "For the site.".into(),
            load,
            why,
            ..SeenSkill::default()
        };
        let by_paths = (Load::Later, Some("its paths name when".to_owned()));
        let (asked, setting) = (super::super::when(true), super::super::when(true).1);
        let setting = setting.map(|why| format!("{why}, by skillOverrides in x"));
        let found = |query: Option<&str>| {
            let skills = vec![
                skill("wrap-up", asked.clone()),
                skill("deploy", (Load::Later, setting.clone())),
                skill("styles", by_paths.clone()),
                skill("open", super::super::when(false)),
            ];
            let found = search_skills(skills, query).skills.into_iter();
            let mut found: Vec<_> = found.map(|s| (s.name, s.when)).collect();
            found.sort();
            found
        };
        let free = |name: &str| (name.to_owned(), None);
        let waits = |name: &str| {
            let when = "only when the user asks for it by name";
            (name.to_owned(), Some(when.to_owned()))
        };
        assert_eq!(found(None), [free("open"), free("styles")]);
        assert_eq!(found(Some("site")), [free("open"), free("styles")]);
        for query in ["wrap-up", "please Wrap up.", "/wrap-up now", "a wrap_up"] {
            assert_eq!(found(Some(query)), [waits("wrap-up")], "{query}");
        }
        assert_eq!(found(Some("deploy")), [waits("deploy")]);
        for query in ["wrap", "up wrap", "wrap all up", "deploying", "pre-deploy"] {
            assert_eq!(found(Some(query)), [], "{query}");
        }
    }

    /// A withheld file is named nowhere, also where nothing but a reason or a
    /// link names it.
    #[test]
    fn a_withheld_file_is_named_in_no_reason_and_reached_by_no_link() {
        const AWAY: &str = "/srv/away/x.md";
        let why = || Some(format!("shadowed by {AWAY} (first)"));
        let mut shape = Shape {
            instructions: vec![
                Instruction {
                    path: "/srv/p/AGENTS.md".into(),
                    why: why(),
                    ..Instruction::default()
                },
                Instruction {
                    path: "/srv/p/link.md".into(),
                    target: Some(AWAY.into()),
                    ..Instruction::default()
                },
            ],
            skills: vec![
                SeenSkill {
                    path: "/srv/p/a/SKILL.md".into(),
                    why: why(),
                    ..SeenSkill::default()
                },
                SeenSkill {
                    path: "/srv/p/b/SKILL.md".into(),
                    target: Some(AWAY.into()),
                    ..SeenSkill::default()
                },
            ],
            hooks: vec![Hook {
                file: "/srv/p/h.json".into(),
                note: why(),
                ..Hook::default()
            }],
            settings: vec![Setting {
                file: "/srv/p/s.json".into(),
                why: why(),
                ..Setting::default()
            }],
            servers: vec![Server {
                file: "/srv/p/s.json".into(),
                why: why(),
                ..Server::default()
            }],
            facts: vec![Fact {
                about: "trust".into(),
                value: None,
                basis: ahjo_harness_contract::shape::Basis::Inferred,
                from: "/srv/p/s.json".into(),
                why: why(),
                modes: vec![],
            }],
            ..Shape::default()
        };
        let named = sources(&mut shape);
        assert!(named.iter().any(|path| path == AWAY), "{named:?}");
        leave_out(&mut shape, &BTreeSet::from([AWAY.to_owned()]));
        let left = serde_json::to_value(&shape).unwrap();
        assert!(!left.to_string().contains(AWAY), "{left:#}");
        for part in [
            "instructions",
            "skills",
            "hooks",
            "settings",
            "servers",
            "facts",
        ] {
            assert_eq!(left[part].as_array().unwrap().len(), 1, "{part}: {left:#}");
        }
    }
}
