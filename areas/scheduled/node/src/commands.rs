//! The scheduled commands, each an MCP tool and an `ahjo scheduled <verb>`:
//! list, show, create, edit, copy, pause, resume, send and delete, as the
//! Scheduled view lists, makes, edits, pauses, resumes, sends and deletes
//! them; capabilities and move-send, for moving one send where the node
//! allows it.

use std::sync::Arc;

use ahjo_core::{Error, NodeId, TypedCommand};
use ahjo_node_kit::mcp::Transport;
use ahjo_node_kit::{Command, Effect};
use ahjo_scheduled_contract::commands::{
    ListedPrompt, ScheduledCapabilities, ScheduledCapable, ScheduledCopy, ScheduledCreate,
    ScheduledDelete, ScheduledDeleted, ScheduledEdit, ScheduledList, ScheduledListed,
    ScheduledMoveSend, ScheduledPause, ScheduledPromptResult, ScheduledResume, ScheduledSend,
    ScheduledSent, ScheduledSessionShown, ScheduledShow, ScheduledShowSession, ScheduledSummary,
};
use ahjo_scheduled_contract::{
    BAD_REQUEST, CHANGED_SENDS, CONFLICT, INTERNAL, MOVES_OFF, NOT_FOUND, Schedule,
    TARGET_NOT_FOUND, Target, UPDATE_REQUIRED, actor_from, schedule, valid_actor,
};
use axum::http::StatusCode;
use jiff::Timestamp;
use schemars::JsonSchema;

use crate::service::{Create, Move, Patch, Scheduled, for_reader, reading};

/// Who a call says made its change, in the one actor convention: `user`,
/// or `agent:<name>`, and `agent:ahjo` when it names nobody. A name that
/// makes no actor, such as `two words`, is refused.
fn actor(by: Option<String>) -> Result<String, Error> {
    let actor = actor_from(by.as_deref().unwrap_or_default());
    if !valid_actor(&actor) {
        return Err(Error::new(
            BAD_REQUEST,
            format!(
                "--by {:?} is no actor: give user, or an agent's name of letters, digits and ._@-",
                by.unwrap_or_default()
            ),
        ));
    }
    Ok(actor)
}

/// What the commands reach.
pub(crate) struct Ctx {
    pub node: NodeId,
    pub scheduled: Arc<Scheduled>,
    /// Whether single sends may be moved here (`[scheduled] moves`).
    pub moves: bool,
}

/// The command `C` names, run by `call`, so its name, request and answer
/// are the contract's that the app calls.
fn command<C, F, Fut>(ctx: &Arc<Ctx>, effect: Effect, call: F) -> Command
where
    C: TypedCommand + JsonSchema,
    C::Output: JsonSchema,
    F: Fn(Arc<Ctx>, C) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<C::Output, Error>> + Send + 'static,
{
    let ctx = ctx.clone();
    Command::for_request(effect, move |args| call(ctx.clone(), args))
        .with_error_status(failure_status)
}

/// The HTTP status of the area's own error codes.
pub(crate) fn failure_status(error: &Error) -> Option<StatusCode> {
    Some(match error.code.as_str() {
        NOT_FOUND => StatusCode::NOT_FOUND,
        BAD_REQUEST | TARGET_NOT_FOUND => StatusCode::BAD_REQUEST,
        CONFLICT | UPDATE_REQUIRED => StatusCode::CONFLICT,
        MOVES_OFF => StatusCode::FORBIDDEN,
        INTERNAL => StatusCode::INTERNAL_SERVER_ERROR,
        _ => return None,
    })
}

/// Every scheduled command.
pub(crate) fn commands(ctx: &Arc<Ctx>) -> Vec<Command> {
    vec![
        command(ctx, Effect::Reads, |ctx, args: ScheduledList| async move {
            let reads = reads_changes(args.reads.as_deref())?;
            reading(reads, list(ctx, args.full.unwrap_or_default())).await
        }),
        command(ctx, Effect::Reads, |ctx, args: ScheduledShow| async move {
            let reads = reads_changes(args.reads.as_deref())?;
            reading(reads, async move {
                let mut prompts = [ctx.scheduled.get(&prompt_id(&ctx, &args.id)?)?];
                ctx.scheduled.with_replaced(&mut prompts).await;
                let [mut scheduled_prompt] = prompts;
                for_reader(&mut scheduled_prompt);
                Ok(ScheduledPromptResult {
                    node: ctx.node.clone(),
                    scheduled_prompt,
                })
            })
            .await
        }),
        command(ctx, Effect::Writes, create),
        command(ctx, Effect::Sets, |ctx, args: ScheduledEdit| async move {
            let reads = reads_changes(args.reads.as_deref())?;
            reading(reads, edit(ctx, args)).await
        }),
        command(ctx, Effect::Writes, copy),
        command(ctx, Effect::Sets, |ctx, args: ScheduledPause| async move {
            let reads = reads_changes(args.reads.as_deref())?;
            reading(reads, async move {
                let by = actor(args.by)?;
                let prompt = ctx.scheduled.pause(&prompt_id(&ctx, &args.id)?, &by)?;
                Ok(ScheduledPromptResult {
                    node: ctx.node.clone(),
                    scheduled_prompt: prompt,
                })
            })
            .await
        }),
        command(ctx, Effect::Sets, |ctx, args: ScheduledResume| async move {
            let reads = reads_changes(args.reads.as_deref())?;
            reading(reads, async move {
                let by = actor(args.by)?;
                let prompt = ctx
                    .scheduled
                    .resume(&prompt_id(&ctx, &args.id)?, &by)
                    .await?;
                Ok(ScheduledPromptResult {
                    node: ctx.node.clone(),
                    scheduled_prompt: prompt,
                })
            })
            .await
        }),
        command(ctx, Effect::Writes, |ctx, args: ScheduledSend| async move {
            let reads = reads_changes(args.reads.as_deref())?;
            reading(reads, async move {
                let by = actor(args.by)?;
                let (prompt, send) = ctx
                    .scheduled
                    .send_now(&prompt_id(&ctx, &args.id)?, &by)
                    .await?;
                Ok(ScheduledSent {
                    scheduled_prompt: prompt,
                    send,
                    node: ctx.node.clone(),
                })
            })
            .await
        }),
        command(
            ctx,
            Effect::Destroys,
            |ctx, args: ScheduledDelete| async move {
                let deleted = prompt_id(&ctx, &args.id)?;
                ctx.scheduled.delete(&deleted)?;
                Ok(ScheduledDeleted {
                    deleted,
                    node: ctx.node.clone(),
                })
            },
        ),
        command(
            ctx,
            Effect::Reads,
            |ctx, _: ScheduledCapabilities| async move {
                Ok(ScheduledCapable {
                    node: ctx.node.clone(),
                    moves: ctx.moves,
                    reads: vec![CHANGED_SENDS.into()],
                })
            },
        )
        // The app's question; an agent asks show or move-send.
        .unsearched(),
        command(ctx, Effect::Sets, move_send),
        command(
            ctx,
            Effect::Reads,
            |ctx, args: ScheduledShowSession| async move {
                let id = prompt_id(&ctx, &args.id)?;
                let session = ctx
                    .scheduled
                    .sent_to(&id, &args.send, &args.session)
                    .await?;
                Ok(ScheduledSessionShown {
                    node: ctx.node.clone(),
                    session,
                })
            },
        )
        // The app's question, before it opens the session.
        .unsearched(),
    ]
}

async fn list(ctx: Arc<Ctx>, full: bool) -> Result<ScheduledListed, Error> {
    let mut prompts = ctx.scheduled.list()?;
    if full {
        ctx.scheduled.with_replaced(&mut prompts).await;
        prompts.iter_mut().for_each(for_reader);
        return Ok(ScheduledListed {
            node: ctx.node.clone(),
            local_zone: schedule::local_zone(),
            scheduled_prompts: prompts
                .into_iter()
                .map(|prompt| ListedPrompt::Full(Box::new(prompt)))
                .collect(),
        });
    }
    let now = ctx.scheduled.now();
    let prompts = prompts
        .into_iter()
        .map(|prompt| {
            // The next send as it goes: moved or passed over where its
            // send is changed.
            let next_send = prompt
                .next_scheduled_send(now)
                .ok()
                .flatten()
                .map(|send| send.effective);
            ListedPrompt::Summary(Box::new(ScheduledSummary {
                id: prompt.id,
                name: prompt.name,
                sessions: prompt.targets.iter().map(Target::label).collect(),
                schedule: prompt.schedule,
                paused: prompt.paused,
                held: prompt.held,
                next_send,
                last_status: prompt.last_status,
            }))
        })
        .collect();
    Ok(ScheduledListed {
        node: ctx.node.clone(),
        local_zone: schedule::local_zone(),
        scheduled_prompts: prompts,
    })
}

/// Whether the caller reads a prompt's changed sends: it names them in
/// `reads`, or it calls over MCP (the command line, a connector), whose
/// answer is read as JSON whole, never decoded against an older contract.
/// A read this node does not know is refused, not ignored.
fn reads_changes(reads: Option<&[String]>) -> Result<bool, Error> {
    let reads = reads.unwrap_or_default();
    if let Some(unknown) = reads.iter().find(|r| *r != CHANGED_SENDS) {
        return Err(Error::new(
            BAD_REQUEST,
            format!("this node does not know the read {unknown:?}; it reads {CHANGED_SENDS}"),
        ));
    }
    Ok(!reads.is_empty() || ahjo_node_kit::mcp::transport() == Some(Transport::Mcp))
}

/// Moves one send, only where this node moves sends; checked before
/// anything else, on every path. Putting a send back at its own time is
/// let through with moves off, so turning them off never takes away the
/// undo.
async fn move_send(ctx: Arc<Ctx>, args: ScheduledMoveSend) -> Result<ScheduledPromptResult, Error> {
    if !ctx.moves && args.to != args.nominal {
        return Err(Error::new(
            MOVES_OFF,
            "this node does not move single sends (only puts one back at its own time); [scheduled] moves = true in its config turns them on",
        ));
    }
    let by = actor(args.by)?;
    let id = prompt_id(&ctx, &args.id)?;
    let m = Move {
        nominal: args.nominal,
        effective: args.effective,
        updated_at: args.updated_at,
        to: args.to,
    };
    let prompt = reading(true, async { ctx.scheduled.move_send(&id, m, &by) }).await?;
    Ok(ScheduledPromptResult {
        node: ctx.node.clone(),
        scheduled_prompt: prompt,
    })
}

/// The id of the prompt an argument names: its id, or the name only one
/// prompt has.
fn prompt_id(ctx: &Ctx, given: &str) -> Result<String, Error> {
    let prompts = ctx.scheduled.list()?;
    if prompts.iter().any(|t| t.id == given) {
        return Ok(given.to_owned());
    }
    let named: Vec<_> = prompts.iter().filter(|t| t.name == given).collect();
    match named[..] {
        [one] => Ok(one.id.clone()),
        [] => Err(Error::new(
            NOT_FOUND,
            format!(
                "scheduled prompt not found: none has the id or name {given:?}; `ahjo scheduled list` shows them"
            ),
        )),
        _ => Err(Error::new(
            BAD_REQUEST,
            format!(
                "{} prompts are named {given:?}: give one's id ({})",
                named.len(),
                named
                    .iter()
                    .map(|t| t.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )),
    }
}

async fn create(ctx: Arc<Ctx>, args: ScheduledCreate) -> Result<ScheduledPromptResult, Error> {
    let by = actor(args.by)?;
    let create = Create {
        name: args.name,
        prompt: from(args.prompt, args.issue.as_deref()),
        targets: targets(args.sessions),
        schedule: schedule(args.every, args.cron, args.at, args.timezone)?
            .ok_or_else(|| Error::new(BAD_REQUEST, "every, cron or at is required"))?,
        enabled: Some(true),
        paused: args.paused.unwrap_or_default(),
        created_by: by.clone(),
        updated_by: by,
    };
    let prompt = ctx.scheduled.create(create).await?;
    Ok(ScheduledPromptResult {
        node: ctx.node.clone(),
        scheduled_prompt: prompt,
    })
}

async fn edit(ctx: Arc<Ctx>, args: ScheduledEdit) -> Result<ScheduledPromptResult, Error> {
    let id = prompt_id(&ctx, &args.id)?;
    let prompt = match args.prompt {
        // A new prompt keeps the issue the line on the one it replaces named.
        Some(prompt) if ahjo_node_kit::from::sender().is_some() => {
            let stored = ctx.scheduled.get(&id)?.prompt;
            let issue = ahjo_node_kit::from::split(&stored)
                .and_then(|(line, _)| ahjo_node_kit::from::issue_of(line))
                .map(str::to_owned);
            Some(from(prompt, issue.as_deref()))
        }
        prompt => prompt,
    };
    let patch = Patch {
        name: args.name,
        prompt,
        targets: args.sessions.map(targets),
        schedule: schedule(args.every, args.cron, args.at, args.timezone)?,
        updated_by: actor(args.by)?,
        seen: args.updated_at,
        ..Default::default()
    };
    let prompt = ctx.scheduled.patch(&id, patch).await?;
    Ok(ScheduledPromptResult {
        node: ctx.node.clone(),
        scheduled_prompt: prompt,
    })
}

async fn copy(ctx: Arc<Ctx>, args: ScheduledCopy) -> Result<ScheduledPromptResult, Error> {
    let from = ctx.scheduled.get(&prompt_id(&ctx, &args.id)?)?;
    let by = actor(args.by)?;
    let create = Create {
        name: args.name.unwrap_or_else(|| format!("{} (copy)", from.name)),
        prompt: from.prompt,
        targets: from.targets,
        schedule: from.schedule,
        enabled: Some(from.enabled),
        paused: true,
        created_by: by.clone(),
        updated_by: by,
    };
    let prompt = ctx.scheduled.create(create).await?;
    Ok(ScheduledPromptResult {
        node: ctx.node.clone(),
        scheduled_prompt: prompt,
    })
}

/// A prompt as an agent's call schedules it: with the line naming the agent
/// first, so each send shows who scheduled it ([`ahjo_node_kit::from`]). An
/// empty prompt is left for the store to refuse as one.
fn from(prompt: String, issue: Option<&str>) -> String {
    match prompt.trim().is_empty() {
        true => prompt,
        false => ahjo_node_kit::from::stamped(prompt, issue),
    }
}

fn targets(sessions: Vec<String>) -> Vec<Target> {
    sessions
        .into_iter()
        .map(|s| {
            let (unix_user, session_name) = s.split_once('/').unwrap_or(("", &s));
            Target {
                session_name: session_name.into(),
                unix_user: unix_user.into(),
            }
        })
        .collect()
}

fn schedule(
    every: Option<i64>,
    cron: Option<String>,
    at: Option<String>,
    timezone: Option<String>,
) -> Result<Option<Schedule>, Error> {
    let timezone = timezone.unwrap_or_default();
    Ok(match (every, cron, at) {
        (None, None, None) => None,
        (Some(every_minutes), None, None) => Some(Schedule {
            kind: "interval".into(),
            every_minutes,
            timezone,
            ..Default::default()
        }),
        (None, Some(expression), None) => Some(Schedule {
            kind: "cron".into(),
            expression,
            timezone,
            ..Default::default()
        }),
        (None, None, Some(at)) => Some(Schedule {
            kind: "once".into(),
            at: Some(instant(&at, &timezone)?),
            timezone,
            ..Default::default()
        }),
        _ => return Err(Error::new(BAD_REQUEST, "give one of every, cron or at")),
    })
}

/// A once's time: an instant with its offset, or a date and time read in
/// the schedule's zone.
fn instant(at: &str, timezone: &str) -> Result<Timestamp, Error> {
    let at = at.trim();
    if let Ok(instant) = at.parse::<Timestamp>() {
        return Ok(instant);
    }
    let bad = || {
        Error::new(
            BAD_REQUEST,
            format!("at {at:?} is not a time such as 2026-12-04T09:00"),
        )
    };
    let civil: jiff::civil::DateTime = at.parse().map_err(|_| bad())?;
    let zone = ahjo_scheduled_contract::schedule::zone(timezone)
        .map_err(|e| Error::new(BAD_REQUEST, e.to_string()))?;
    // A time the clock skips, or shows twice, as summer time begins or
    // ends, is not one instant: the caller names it with its offset.
    zone.to_ambiguous_timestamp(civil)
        .unambiguous()
        .map_err(|_| {
            Error::new(
                BAD_REQUEST,
                format!(
                    "at {at:?} is skipped or comes twice in {timezone:?} as the clock changes; give it with its offset"
                ),
            )
        })
}
