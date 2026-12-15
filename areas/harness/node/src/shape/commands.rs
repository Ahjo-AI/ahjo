//! Typed commands for reading and editing harness configuration.

use super::{Roots, edit};
use ahjo_core::{Error, TypedCommand};
use ahjo_files_contract::{OUTSIDE_ROOTS, commands::FileStat};
use ahjo_harness_contract::FAILED;
use ahjo_harness_contract::commands::{
    AtNode, CreateHook, DeleteHook, EditHook, EditSetting, HookEdited, ReadFile, ShowShape,
    SwitchHook,
};
use ahjo_harness_contract::shape::{
    HookAt, HookChange, HookEdit, HookSpec, INVALID, NOT_FOUND, STALE, SettingEdit, Write,
};
use ahjo_node_kit::{Command, Effect, mcp::Commands};
use axum::http::StatusCode;
use schemars::JsonSchema;
use serde::Serialize;
use serde_json::Value;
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
    vec![
        cx.on_path(
            Effect::Reads,
            |a: &ShowShape| &a.dir,
            |r, a: ShowShape| super::read(r, &a.dir, a.harness.as_deref().unwrap_or("claude")),
        ),
        cx.on_path(
            Effect::Reads,
            |a: &ReadFile| &a.path,
            |r, a: ReadFile| edit::read_text(r, &a.path),
        ),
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
