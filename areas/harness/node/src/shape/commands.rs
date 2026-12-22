//! Typed commands for reading and editing harness configuration.

use super::{Roots, edit};
use ahjo_core::{Error, TypedCommand};
use ahjo_files_contract::{OUTSIDE_ROOTS, commands::FileStat};
use ahjo_harness_contract::FAILED;
use ahjo_harness_contract::commands::{
    AtNode, CreateHook, DeleteHook, EditHook, EditSetting, FoundSkill, HookEdited, ReadFile,
    ReadSkill, SearchSkills, ShowShape, SkillRead, SkillsFound, SwitchHook,
};
use ahjo_harness_contract::shape::{
    HookAt, HookChange, HookEdit, HookSpec, INVALID, Instruction, Load, NOT_FOUND, STALE,
    SeenSkill, SettingEdit, Shape, Write,
};
use ahjo_node_kit::{Command, Effect, mcp::Commands};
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
    tokio::task::spawn_blocking(work)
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
            |a: &ReadFile| &a.path,
            |r, a: ReadFile| edit::read_text(r, &a.path),
        ),
        skill_search,
        skill_read,
        cx.on_path(
            Effect::Destroys,
            |a: &Write| &a.path,
            |r, a: Write| edit::write_text(r, &a),
        ),
        cx.command(Effect::Writes, |r, a: CreateHook| {
            change_hook(
                r,
                a.harness,
                a.file,
                HookChange::Add {
                    hook: HookSpec {
                        event: a.event,
                        matcher: a.matcher,
                        command: a.command,
                        timeout: a.timeout,
                    },
                },
            )
        }),
        cx.command(Effect::Sets, |r, a: EditHook| {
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
                    was: a.was,
                    hook: HookSpec {
                        event: a.new_event.unwrap_or(a.event),
                        matcher: a.new_matcher,
                        command: a.new_command,
                        timeout: a.new_timeout,
                    },
                },
            )
        }),
        cx.command(Effect::Destroys, |r, a: DeleteHook| {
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
                    was: a.was,
                },
            )
        }),
        cx.command(Effect::Sets, |r, a: SwitchHook| {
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
                    was: a.was,
                    on: a.on,
                },
            )
        }),
        cx.command(Effect::Sets, |r, a: EditSetting| {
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
        }),
    ]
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
    if !ahjo_node_kit::mcp::through_connectors() {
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
    match stated.times.first() {
        Some(Some(_)) => Ok(()),
        _ => Err(Error::new(
            OUTSIDE_ROOTS,
            format!(
                "{path} is not served to a chat: it is outside the files roots, withheld, or not there"
            ),
        )),
    }
}

impl CommandContext {
    /// The command `C` names: `work` on the node's roots, its answer
    /// stamped with the node.
    fn command<C, O>(&self, effect: Effect, work: fn(&Roots, C) -> Result<O, Error>) -> Command
    where
        C: TypedCommand<Output = AtNode<O>> + JsonSchema + Send + 'static,
        O: Serialize + JsonSchema + Send + 'static,
    {
        let (roots, node) = (self.roots.clone(), self.node.clone());
        Command::for_request(effect, move |input| {
            let (roots, node) = (roots.clone(), node.clone());
            async move {
                let roots =
                    roots.ok_or_else(|| Error::new(FAILED, "this node has no home folder"))?;
                let result = blocking(move || work(&roots, input)).await?;
                Ok(AtNode { result, node })
            }
        })
        .with_error_status(failure_status)
    }

    /// As [`Self::command`], for a command on the path `named` gives:
    /// refused to a chat where Files would not serve it
    /// ([`served_to_this_call`]).
    fn on_path<C, O>(
        &self,
        effect: Effect,
        named: fn(&C) -> &String,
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
                served_to_this_call(&files, &roots, named(&input)).await?;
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
        Command::for_request(Effect::Reads, move |input: ShowShape| {
            let (roots, node, files) = (roots.clone(), node.clone(), files.clone());
            async move {
                let roots =
                    roots.ok_or_else(|| Error::new(FAILED, "this node has no home folder"))?;
                served_to_this_call(&files, &roots, &input.dir).await?;
                let mut result = blocking(move || {
                    let harness = input.harness.as_deref().unwrap_or("claude");
                    super::read(&roots, &input.dir, harness)
                })
                .await?;
                let from = sources(&result);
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

/// The files on this machine that what `shape` holds comes from.
fn sources(shape: &Shape) -> Vec<String> {
    let mut out = BTreeSet::new();
    out.extend(shape.instructions.iter().map(|i| &i.path));
    out.extend(shape.skills.iter().map(|s| &s.path));
    out.extend(shape.hooks.iter().map(|h| &h.file));
    out.extend(shape.settings.iter().map(|s| &s.file));
    out.extend(shape.servers.iter().map(|s| &s.file));
    out.extend(shape.facts.iter().map(|f| &f.from));
    out.extend(shape.files.iter().filter(|f| f.present).map(|f| &f.path));
    out.extend(shape.instructions.iter().filter_map(|i| i.from.as_ref()));
    out.into_iter()
        .map(String::as_str)
        .chain(shape.notes.iter().flat_map(|note| super::noted(note)))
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
    let left_out = keep_instructions(&mut shape.instructions, withheld)
        + keep(&mut shape.skills, |s| !gone(&s.path))
        + keep(&mut shape.hooks, |h| !gone(&h.file))
        + keep(&mut shape.settings, |s| !gone(&s.file))
        + keep(&mut shape.servers, |s| !gone(&s.file))
        + keep(&mut shape.facts, |f| !gone(&f.from));
    shape.files.retain(|f| !gone(&f.path));
    let named = |text: &str| withheld.iter().any(|path| text.contains(path.as_str()));
    shape.notes.retain(|note| !named(note));
    let said = |text: &mut Option<String>| {
        if text.as_deref().is_some_and(named) {
            *text = Some("by a file that is not served to a chat".into());
        }
    };
    shape.instructions.iter_mut().for_each(|i| said(&mut i.why));
    shape.skills.iter_mut().for_each(|s| said(&mut s.why));
    shape.hooks.iter_mut().for_each(|h| said(&mut h.note));
    shape.settings.iter_mut().for_each(|s| said(&mut s.why));
    shape.servers.iter_mut().for_each(|s| said(&mut s.why));
    shape.facts.iter_mut().for_each(|f| said(&mut f.why));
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
            withheld.contains(&i.path) || i.from.as_ref().is_some_and(|from| lost.contains(from))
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
    if !ahjo_node_kit::mcp::through_connectors() || paths.is_empty() {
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
            (words.is_empty() || score > 0).then_some((
                score,
                FoundSkill {
                    name: s.name,
                    description: s.description,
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
