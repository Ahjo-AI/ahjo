use crate::brain::{Brain, Precondition, Refusal};
use ahjo_brain_contract::{
    BAD_REQUEST, BASE_REQUIRED, BRAIN_ERROR, CHECK_REFUSED, NOT_FOUND, UNAVAILABLE,
    commands::{
        BrainChange, BrainChangesResult, BrainCollectionResult, BrainCollectionsResult,
        BrainDelete, BrainDeleted, BrainFilesResult, BrainListChanges, BrainListCollection,
        BrainListCollections, BrainListDays, BrainListFiled, BrainListFiles, BrainPage, BrainRead,
        BrainReadTexts, BrainSaved, BrainSearch, BrainSearchResults, BrainSend, BrainSent,
        BrainSync, BrainTextsResult, BrainWrite,
    },
};
use ahjo_core::{Error, TypedCommand};
use ahjo_node_kit::{Command, Effect};
use ahjo_term::Sessions;
use schemars::JsonSchema;
use std::sync::Arc;

struct Ctx {
    brain: Arc<Brain>,
    node: String,
    sessions: Option<Arc<dyn Sessions>>,
}

fn command<Input, F, Fut>(ctx: &Arc<Ctx>, effect: Effect, handler: F) -> Command
where
    Input: TypedCommand + JsonSchema,
    Input::Output: JsonSchema,
    F: Fn(Arc<Ctx>, Input) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<Input::Output, Error>> + Send + 'static,
{
    let ctx = ctx.clone();
    Command::for_request(effect, move |args| handler(ctx.clone(), args))
}

fn refused(error: Refusal) -> Error {
    Error::new(error.code(), error.message)
}

pub fn commands(
    brain: Arc<Brain>,
    node: String,
    sessions: Option<Arc<dyn Sessions>>,
) -> Vec<Command> {
    let ctx = Arc::new(Ctx {
        brain,
        node,
        sessions,
    });
    vec![
        command(&ctx, Effect::Reads, |ctx, args: BrainSearch| async move {
            let searched = ctx.brain.search(&args.query).await.map_err(refused)?;
            Ok(BrainSearchResults {
                node: ctx.node.clone(),
                results: searched.found,
                truncated: searched.is_cut,
                partial: searched.partial,
                unmended: searched.unmended,
            })
        })
        .with_error_status(|error| {
            (error.code == BRAIN_ERROR).then_some(axum::http::StatusCode::BAD_GATEWAY)
        }),
        command(&ctx, Effect::Reads, |ctx, args: BrainRead| async move {
            let page = ctx.brain.page(&args.path).await.map_err(refused)?;
            Ok(BrainPage {
                node: ctx.node.clone(),
                page,
            })
        }),
        command(&ctx, Effect::Writes, save).with_error_status(change_status),
        command(&ctx, Effect::Destroys, delete).with_error_status(change_status),
        command(
            &ctx,
            Effect::Reads,
            |ctx, _: BrainListCollections| async move {
                let collections = ctx.brain.collections().await.map_err(refused)?;
                Ok(BrainCollectionsResult {
                    node: ctx.node.clone(),
                    collections,
                })
            },
        ),
        command(&ctx, Effect::Reads, changes),
        command(&ctx, Effect::Reads, |ctx, _: BrainListFiles| async move {
            Ok(BrainFilesResult {
                node: ctx.node.clone(),
                files: ctx.brain.files().await.map_err(refused)?,
            })
        }),
        command(
            &ctx,
            Effect::Reads,
            |ctx, args: BrainReadTexts| async move {
                Ok(BrainTextsResult {
                    node: ctx.node.clone(),
                    texts: ctx.brain.texts(args.paths).await.map_err(refused)?,
                })
            },
        ),
        command(&ctx, Effect::Reads, collection),
        command(&ctx, Effect::Writes, send),
        command(&ctx, Effect::Reads, |ctx, args: BrainSync| async move {
            ctx.brain.synced(args.after).await.map_err(refused)
        }),
        command(&ctx, Effect::Reads, |ctx, _: BrainListDays| async move {
            ctx.brain.worked().await.map_err(refused)
        }),
        command(&ctx, Effect::Reads, |ctx, _: BrainListFiled| async move {
            ctx.brain.filed().await.map_err(refused)
        }),
    ]
}

/// A change Citadel's brain check refused is the caller's to fix; one
/// Citadel failed otherwise (a hook) is Citadel's.
fn change_status(error: &Error) -> Option<axum::http::StatusCode> {
    match error.code.as_str() {
        CHECK_REFUSED => Some(axum::http::StatusCode::UNPROCESSABLE_ENTITY),
        BASE_REQUIRED => Some(axum::http::StatusCode::PRECONDITION_REQUIRED),
        BRAIN_ERROR => Some(axum::http::StatusCode::BAD_GATEWAY),
        _ => None,
    }
}

/// How many pages one collection read gives when not asked, and at most.
const COLLECTION_DEFAULT: usize = 200;
const COLLECTION_LIMIT: usize = 1000;

async fn collection(
    ctx: Arc<Ctx>,
    args: BrainListCollection,
) -> Result<BrainCollectionResult, Error> {
    if args.limit == Some(0) {
        return Err(Error::new(
            BAD_REQUEST,
            "limit must be a positive whole number",
        ));
    }
    let limit = args
        .limit
        .unwrap_or(COLLECTION_DEFAULT)
        .min(COLLECTION_LIMIT);
    let read = ctx.brain.collection(&args.name).await.map_err(refused)?;
    // By path: the cursor is the last path given.
    let mut pages: Vec<_> = read
        .found
        .into_iter()
        .filter(|listed| {
            args.cursor
                .as_deref()
                .is_none_or(|after| listed.page.path.as_str() > after)
        })
        .collect();
    let next_cursor = (pages.len() > limit).then(|| pages[limit - 1].page.path.clone());
    pages.truncate(limit);
    Ok(BrainCollectionResult {
        node: ctx.node.clone(),
        pages,
        error: read.error,
        next_cursor,
    })
}

/// What a write's arguments allow it to change.
fn precondition(args: &BrainWrite) -> Result<Precondition, Error> {
    let new = args.new.unwrap_or(false);
    let replace = args.replace.unwrap_or(false);
    match (new, replace, args.base.clone()) {
        (false, false, None) => Ok(Precondition::None),
        (true, false, None) => Ok(Precondition::New),
        (false, true, None) => Ok(Precondition::Replace),
        (false, false, Some(base)) => Ok(Precondition::Base(base)),
        _ => Err(Error::new(
            BAD_REQUEST,
            "Give one of new (create the page), base (change it from that commit) \
             and replace (overwrite it)",
        )),
    }
}

async fn save(ctx: Arc<Ctx>, args: BrainWrite) -> Result<BrainSaved, Error> {
    let precondition = precondition(&args)?;
    // Finish the page save and commit even if the caller stops waiting.
    let brain = ctx.brain.clone();
    let task = tokio::spawn(async move {
        brain
            .save(
                &args.path,
                &args.text,
                args.summary.as_deref().unwrap_or(""),
                precondition,
            )
            .await
    });
    let saved = task
        .await
        .map_err(|error| Error::new(BRAIN_ERROR, format!("Save stopped: {error}")))?
        .map_err(refused)?;
    Ok(BrainSaved {
        node: ctx.node.clone(),
        path: saved.path,
        committed: saved.committed,
        commit: saved.commit,
    })
}

async fn delete(ctx: Arc<Ctx>, args: BrainDelete) -> Result<BrainDeleted, Error> {
    // Finish the removal and its commit even if the caller stops waiting.
    let brain = ctx.brain.clone();
    let task = tokio::spawn(async move {
        brain
            .delete(&args.path, &args.summary, args.base.as_deref())
            .await
    });
    let (path, commit) = task
        .await
        .map_err(|error| Error::new(BRAIN_ERROR, format!("Delete stopped: {error}")))?
        .map_err(refused)?;
    Ok(BrainDeleted {
        node: ctx.node.clone(),
        path,
        commit,
    })
}

async fn changes(ctx: Arc<Ctx>, args: BrainListChanges) -> Result<BrainChangesResult, Error> {
    if args.limit == Some(0) {
        return Err(Error::new(
            BAD_REQUEST,
            "limit must be a positive whole number",
        ));
    }
    let read = ctx.brain.changes(args.limit).await.map_err(refused)?;
    let changes = read
        .found
        .into_iter()
        .map(|change| BrainChange {
            commit: change.commit,
            paths: change
                .pages
                .iter()
                .map(|page| page.path.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            pages: change.pages,
        })
        .collect();
    Ok(BrainChangesResult {
        node: ctx.node.clone(),
        changes,
        error: read.error,
    })
}

async fn send(ctx: Arc<Ctx>, args: BrainSend) -> Result<BrainSent, Error> {
    let page = ctx.brain.page(&args.path).await.map_err(refused)?;
    let sessions = ctx.sessions.as_ref().ok_or_else(|| {
        Error::new(
            UNAVAILABLE,
            "No terminal sessions are available on this node",
        )
    })?;
    let target = args.session;
    let found: Vec<_> = sessions
        .listed()
        .await
        .map_err(|error| Error::new(UNAVAILABLE, format!("{error:#}")))?
        .into_iter()
        .filter(|session| {
            session.id == target
                || (session.user.is_none() && session.name == target)
                || session
                    .user
                    .as_ref()
                    .is_some_and(|user| format!("{user}/{}", session.name) == target)
        })
        .collect();
    let session = match found.as_slice() {
        [session] => session,
        [] => return Err(Error::new(NOT_FOUND, format!("No session {target}"))),
        _ => {
            return Err(Error::new(
                BAD_REQUEST,
                format!("Session {target} is ambiguous"),
            ));
        }
    };
    let error = |error: anyhow::Error| Error::new(BRAIN_ERROR, error.to_string());
    let pane = sessions.active_pane(&session.id).await.map_err(error)?;
    let reference = format!("brain page {}", page.file);
    sessions
        .deliver(pane, reference.clone(), true)
        .await
        .map_err(error)?
        .await
        .map_err(error)?;
    Ok(BrainSent {
        node: ctx.node.clone(),
        session: session.id.clone(),
        reference,
        sent: true,
    })
}
