//! The host, process, service and timer commands shared by the app, CLI
//! and MCP.

use std::{sync::Arc, time::Duration};

use ahjo_core::{Error, TypedCommand};
use ahjo_host_contract::{
    BAD_REQUEST, NOT_FOUND, Outcome, Process, ProcessKind, SERVICE_FAILED, SERVICE_UNCONFIRMED,
    commands::{
        HostShow, LoadShow, ProcessActed, ProcessList, ProcessRestart, ProcessShow, ProcessShown,
        ProcessStart, ProcessStop, ProcessesListed, ServiceActed, ServiceList, ServiceLogged,
        ServiceRead, ServiceRestart, ServiceShow, ServiceShown, ServiceStart, ServiceStop,
        ServicesListed, TimerList, TimersListed,
    },
};
use ahjo_node_kit::{Command, Effect, events::Log};
use axum::http::StatusCode;
use schemars::JsonSchema;

use crate::host::{
    self,
    processes::{Change, LOG_LINES, Processes, service},
    timers, units,
};

struct Ctx {
    processes: Arc<Processes>,
    events: Arc<Log>,
    node: String,
    #[cfg(target_os = "linux")]
    load: Arc<crate::load::Load>,
}

fn command<C, F, Fut>(ctx: &Arc<Ctx>, effect: Effect, handler: F) -> Command
where
    C: TypedCommand + JsonSchema,
    C::Output: JsonSchema,
    F: Fn(Arc<Ctx>, C) -> Fut + Send + Sync + 'static,
    Fut: Future<Output = Result<C::Output, Error>> + Send + 'static,
{
    let ctx = ctx.clone();
    Command::for_request(effect, move |args| handler(ctx.clone(), args))
}

pub(crate) fn commands(
    processes: Arc<Processes>,
    events: Arc<Log>,
    node: String,
    #[cfg(target_os = "linux")] load: Arc<crate::load::Load>,
) -> Vec<Command> {
    let ctx = Arc::new(Ctx {
        processes,
        events,
        node,
        #[cfg(target_os = "linux")]
        load,
    });
    vec![
        command(&ctx, Effect::Reads, |ctx, args: HostShow| async move {
            Ok(host::now(
                Duration::from_millis(500),
                &ctx.events,
                ctx.node.clone(),
                args.full.unwrap_or_default(),
                ctx.processes.private_list(),
            )
            .await)
        }),
        command(&ctx, Effect::Reads, |ctx, _: ProcessList| async move {
            let (processes, errors) = ctx.processes.list().await;
            Ok(ProcessesListed {
                node: ctx.node.clone(),
                processes,
                errors,
            })
        }),
        command(&ctx, Effect::Reads, |ctx, args: ProcessShow| async move {
            let process = ctx.processes.one(&args.id).await?;
            Ok(ProcessShown {
                node: ctx.node.clone(),
                process,
            })
        }),
        command(&ctx, Effect::Sets, |ctx, args: ProcessStart| {
            act(ctx, args.id, Change::Start)
        })
        .with_error_status(action_status),
        command(&ctx, Effect::Sets, |ctx, args: ProcessStop| {
            act(ctx, args.id, Change::Stop)
        })
        .with_error_status(action_status),
        command(&ctx, Effect::Writes, |ctx, args: ProcessRestart| {
            act(ctx, args.id, Change::Restart)
        })
        .with_error_status(action_status),
        command(&ctx, Effect::Reads, |ctx, _: ServiceList| async move {
            let (processes, errors) = ctx.processes.list().await;
            let services: Vec<_> = processes
                .iter()
                .filter(|p| p.kind == ProcessKind::Service)
                .map(service)
                .collect();
            // A list is refused only when nothing could be read at all.
            if services.is_empty() && !errors.is_empty() {
                return Err(Error::new(
                    ahjo_host_contract::UNAVAILABLE,
                    errors.join("; "),
                ));
            }
            Ok(ServicesListed {
                node: ctx.node.clone(),
                services,
                errors,
            })
        }),
        command(&ctx, Effect::Reads, |ctx, args: ServiceShow| async move {
            a_service(&args.id)?;
            let process = ctx.processes.one(&args.id).await?;
            Ok(ServiceShown {
                node: ctx.node.clone(),
                service: service(&process),
            })
        }),
        command(&ctx, Effect::Sets, |ctx, args: ServiceStart| {
            act_service(ctx, args.id, Change::Start)
        })
        .with_error_status(action_status),
        command(&ctx, Effect::Sets, |ctx, args: ServiceStop| {
            act_service(ctx, args.id, Change::Stop)
        })
        .with_error_status(action_status),
        command(&ctx, Effect::Writes, |ctx, args: ServiceRestart| {
            act_service(ctx, args.id, Change::Restart)
        })
        .with_error_status(action_status),
        command(&ctx, Effect::Reads, |ctx, args: ServiceRead| async move {
            a_service(&args.id)?;
            let log = ctx
                .processes
                .log(
                    &args.id,
                    args.lines.unwrap_or(LOG_LINES),
                    args.invocation.as_deref(),
                )
                .await?;
            Ok(ServiceLogged {
                node: ctx.node.clone(),
                log,
            })
        }),
        command(&ctx, Effect::Reads, |ctx, args: TimerList| async move {
            let now = units::now_ms();
            let from = args.from.unwrap_or(now.saturating_sub(timers::BACK));
            let until = args.until.unwrap_or(now + timers::AHEAD);
            if from >= until {
                return Err(Error::new(
                    BAD_REQUEST,
                    format!("--from {from} is not before --until {until}"),
                ));
            }
            // The node's own zone only where none is asked for: a zone it
            // does not know is refused, not read as another.
            let zone = match args.zone.as_deref().map(str::trim) {
                None => jiff::tz::TimeZone::system(),
                Some(name) => ahjo_core::zone::named(name).ok_or_else(|| {
                    Error::new(
                        BAD_REQUEST,
                        format!("--zone {name:?} is not a known time zone"),
                    )
                })?,
            };
            let (timers, errors, unread) = timers::list(&ctx.processes, from, until, &zone).await;
            Ok(TimersListed {
                node: ctx.node.clone(),
                from,
                until,
                timers,
                errors,
                unread: Some(unread),
            })
        }),
        command(&ctx, Effect::Reads, |ctx, args: LoadShow| async move {
            #[cfg(target_os = "linux")]
            {
                let now = host::units::now_ms();
                ctx.load.clone().show(args, ctx.node.clone(), now).await
            }
            #[cfg(not(target_os = "linux"))]
            {
                let _ = (ctx, args);
                Err(Error::new(
                    ahjo_host_contract::UNAVAILABLE,
                    "The machine's records are kept on Linux only",
                ))
            }
        }),
    ]
}

/// Acts on a process: its state after, or the failure as an error whose
/// code says whether systemd refused or did not answer.
async fn acted(
    ctx: &Ctx,
    id: &str,
    change: Change,
) -> Result<(Process, Vec<String>, Outcome), Error> {
    let (process, errors, outcome) = ctx.processes.act(id, change).await?;
    let code = match outcome {
        Outcome::Failed => SERVICE_FAILED,
        Outcome::Unconfirmed => SERVICE_UNCONFIRMED,
        Outcome::Done => return Ok((process, errors, outcome)),
    };
    Err(Error::new(code, errors.join("; ")))
}

async fn act(ctx: Arc<Ctx>, id: String, change: Change) -> Result<ProcessActed, Error> {
    let (process, errors, outcome) = acted(&ctx, &id, change).await?;
    Ok(ProcessActed {
        node: ctx.node.clone(),
        process,
        errors,
        outcome,
    })
}

/// Refuses an id that names no service: `ahjo service` keeps to the
/// processes that are services, as `service list` gives them.
fn a_service(id: &str) -> Result<(), Error> {
    match ahjo_host_contract::parse_process_id(id) {
        Some((ahjo_host_contract::ProcessManager::Windows, _)) | None => {}
        Some((_, unit)) if unit.ends_with(".service") => return Ok(()),
        Some(_) => {}
    }
    Err(Error::new(
        NOT_FOUND,
        format!("{id} is no service: `ahjo process` gives and acts on every process"),
    ))
}

async fn act_service(ctx: Arc<Ctx>, id: String, change: Change) -> Result<ServiceActed, Error> {
    a_service(&id)?;
    let (process, errors, outcome) = acted(&ctx, &id, change).await?;
    Ok(ServiceActed {
        node: ctx.node.clone(),
        service: service(&process),
        errors,
        outcome,
    })
}

fn action_status(error: &Error) -> Option<StatusCode> {
    match error.code.as_str() {
        SERVICE_FAILED => Some(StatusCode::BAD_GATEWAY),
        SERVICE_UNCONFIRMED => Some(StatusCode::GATEWAY_TIMEOUT),
        _ => None,
    }
}
