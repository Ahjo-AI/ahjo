//! Typed relay authoring commands.

use ahjo_core::{Error, TypedCommand};
use ahjo_node_kit::{Command, Effect};
pub(crate) use ahjo_relay_engine::shell_word;
use ahjo_relay_engine::{AdmissionFailure, Harnesses, validate};
use ahjo_relays_contract::{
    self as wire, CommentKind, CommentPatch, LayoutPatch, Precondition, RunStart,
    commands::*,
    document::CommentsDocument,
    document_commands::{AppliedRelay, ApplyRelay, ExportRelay, ExportedRelay},
};
use schemars::JsonSchema;
use serde_json::{Value, json};

use crate::{Relays, run_commands, sketch};

pub const DOCUMENT_FILE_ARGUMENTS: &[(&str, &str)] = &[(ApplyRelay::NAME, "document")];

pub const NAMES: &[&str] = ahjo_core::command_names!(wire::commands::NAMES, run_commands::NAMES);

pub(super) fn command<C>(
    m: &Relays,
    effect: Effect,
    handler: fn(&Relays, C) -> Result<C::Output, Error>,
) -> Command
where
    C: TypedCommand + JsonSchema + Send,
    C::Output: JsonSchema,
{
    let m = m.clone();
    Command::for_request(effect, move |input| {
        let m = m.clone();
        async move { blocking(move || handler(&m, input)).await }
    })
}

pub fn commands(m: &Relays) -> Vec<Command> {
    use Effect::*;
    let start = m.clone();
    let mut commands = vec![
        command(m, Reads, |m, _: RelayList| {
            // The small shape is drawn by the app's lists from the Relays
            // frame; a reader of this answer, often an agent, has no use
            // for it.
            let mut relays = m.store.list_relays()?;
            for relay in &mut relays {
                relay.shape = None;
            }
            Ok(RelaysListed {
                node: m.node.clone(),
                relays,
            })
        }),
        command(m, Reads, |m, _: RelayRepositories| {
            Ok(RelayRepositoriesListed {
                node: m.node.clone(),
                repositories: m.coordinator.repositories(),
            })
        }),
        command(m, Reads, |m, _: RelayArchives| {
            Ok(RelayArchivesListed {
                node: m.node.clone(),
                archives: m.store.relay_archives()?,
            })
        }),
        command(m, Destroys, |m, args: RelayPurge| {
            Ok(RelayPurged {
                node: m.node.clone(),
                removed: m.store.remove_relay_archive(
                    required(&args.slug, "slug")?,
                    required(&args.archive_id, "archive_id")?,
                )?,
            })
        }),
        command(m, Reads, show),
        command(m, Reads, check_relay),
        command(m, Writes, create),
        command(m, Reads, |m, _: RelayExamples| {
            Ok(RelayExamplesListed {
                node: m.node.clone(),
                examples: wire::EXAMPLES
                    .iter()
                    .map(|example| RelayExample {
                        name: example.name.into(),
                        title: example.title.into(),
                        about: example.about.into(),
                    })
                    .collect(),
            })
        }),
        command(m, Reads, export_document),
        command(m, Destroys, apply_document),
        command(m, Destroys, edit),
        command(m, Reads, |m, args: RelayListComments| {
            let current = m.store.comments_edit(required(&args.relay, "relay")?)?;
            Ok(RelayCommentsListed {
                node: m.node.clone(),
                comments: CommentsDocument::from_comments(current.comments, current.etag),
            })
        }),
        command(m, Reads, |m, args: RelayHistory| {
            Ok(RelayHistoryListed {
                node: m.node.clone(),
                revisions: m.store.relay_history(required(&args.relay, "relay")?)?,
            })
        }),
        command(m, Writes, |m, args: RelayComment| {
            let on = args.on.unwrap_or_default();
            add(
                m,
                CommentKind::Change,
                args.relay,
                args.text,
                on,
                args.author,
                args.etag,
            )
        }),
        command(m, Writes, |m, args: RelayAnnotate| {
            let on = args.on.unwrap_or_default();
            add(
                m,
                CommentKind::Annotation,
                args.relay,
                args.text,
                on,
                args.author,
                args.etag,
            )
        }),
        command(m, Destroys, reply),
        command(m, Writes, resolve),
        command(m, Reads, |m, args: LayoutShow| {
            let layout = m.store.layout_edit(required(&args.relay, "relay")?)?;
            Ok(LayoutShown {
                node: m.node.clone(),
                layout: layout.layout,
                etag: layout.etag,
            })
        }),
        command(m, Sets, edit_layout),
        command(m, Sets, |m, args: RelayArrange| {
            arrange(m, required(&args.relay, "relay")?, None)
        }),
        command(m, Destroys, delete),
        Command::for_request(Writes, move |args: RelayRun| start_run(start.clone(), args)),
    ];
    commands.extend(run_commands::commands(m));
    commands
}

fn create(m: &Relays, args: RelayCreate) -> Result<RelayCreated, Error> {
    let given_slug = args.slug.trim();
    let requested_title = args.title.as_deref().unwrap_or_default().trim();
    let unnamed = given_slug.is_empty() && requested_title.is_empty();
    let source = match args.copy_of.as_deref().filter(|s| !s.is_empty()) {
        Some(_) if args.example.is_some() || args.steps.is_some() => {
            return Err(bad(
                "--copy-of copies a whole relay; leave out --example and --steps",
            ));
        }
        Some(source) => Some(m.store.relay_edit(source)?.relay),
        None => None,
    };
    let copy_title = source.as_ref().map(|s| format!("{} copy", s.title));
    let title = if let Some(title) = copy_title.as_deref().filter(|_| requested_title.is_empty()) {
        title
    } else if unnamed {
        "Untitled relay"
    } else if requested_title.is_empty() && args.example.is_none() {
        given_slug
    } else {
        requested_title
    };
    let slug = if given_slug.is_empty() {
        slug_from_title(title)
    } else {
        given_slug.to_owned()
    };
    if slug.is_empty() {
        return Err(bad("Relay name must contain a letter or number"));
    }
    let steps = sketch::steps(args.steps.as_deref().unwrap_or_default());
    if !steps.is_empty() && args.example.is_some() {
        return Err(bad("--steps sketches a new relay; leave out --example"));
    }
    let actor = args
        .updated_by
        .as_deref()
        .filter(|a| !a.is_empty())
        .unwrap_or("agent:ahjo");
    let mut created = None;
    for suffix in 1..=100 {
        let name = if suffix == 1 {
            slug.clone()
        } else {
            format!("{slug}-{suffix}")
        };
        let display = if suffix == 1 {
            title.to_owned()
        } else {
            format!("{title} {suffix}")
        };
        let result = match (&args.example, &source) {
            (Some(example), _) => m.store.create_example(&name, &display, example, actor),
            (_, Some(source)) => m.store.copy_relay(&name, &display, &source.slug, actor),
            _ => m.store.create_relay(&name, &display, actor),
        };
        match result {
            Ok(edit) => {
                created = Some(edit);
                break;
            }
            Err(e) if e.code == "already_exists" && unnamed && suffix < 100 => continue,
            Err(e) => return Err(e),
        }
    }
    let created = created.ok_or_else(|| bad("no untitled relay name available"))?;
    sketch::fill(
        m,
        &created.relay.id,
        &created.relay.slug,
        &steps,
        args.about.as_deref().unwrap_or_default(),
        actor,
    )?;
    let saved = m.store.relay_edit(&created.relay.slug)?;
    let relay = saved.relay;
    m.changed();
    let slug = shell_word(&relay.slug);
    Ok(RelayCreated {
        node: m.node.clone(),
        created: relay.slug,
        id: relay.id,
        title: relay.title,
        rev: relay.rev,
        steps: relay
            .steps
            .into_iter()
            .map(|step| SketchStep {
                id: step.id,
                title: step.title,
            })
            .collect(),
        next: [
            format!("ahjo relay show {slug}"),
            format!("ahjo relay validate {slug}"),
        ],
    })
}

fn slug_from_title(title: &str) -> String {
    let mut slug = String::new();
    let mut separator = false;
    for c in title.trim().to_lowercase().chars() {
        if c.is_alphanumeric() {
            slug.push(c);
            separator = false;
        } else if !slug.is_empty() && !separator {
            slug.push('-');
            separator = true;
        }
        if slug.len() >= 64 {
            break;
        }
    }
    slug.trim_matches('-').to_owned()
}

fn show(m: &Relays, args: RelayShow) -> Result<RelayShown, Error> {
    let id = required(&args.relay, "relay")?;
    let current = m.store.relay_edit(id)?;
    if args.full {
        return Ok(RelayShown::Full(Box::new(RelayDefinition {
            node: m.node.clone(),
            relay: current.relay,
            etag: current.etag,
        })));
    }
    let comments = m.store.comments_edit(id)?.comments;
    let report = validate(
        &current.relay,
        &m.store.saved_agents(),
        &Harnesses::from_host(),
    );
    Ok(RelayShown::Summary(Box::new(crate::handover::handover(
        m.node.clone(),
        &current.relay,
        &m.store.saved_agents(),
        &comments,
        &report.errors,
        &report.warnings,
    ))))
}

fn check_relay(m: &Relays, args: RelayValidate) -> Result<RelayValidated, Error> {
    let edit = m.store.relay_edit(required(&args.relay, "relay")?)?;
    let report = validate(
        &edit.relay,
        &m.store.saved_agents(),
        &Harnesses::from_host(),
    );
    // An unwired Input is allowed in a draft, but makes admission fail.
    let unwired = report
        .warnings
        .iter()
        .find(|f| f.code == wire::Code::RelayNotRunnable);
    let slug = shell_word(&edit.relay.slug);
    let valid = report.errors.is_empty() && unwired.is_none();
    let next = if valid {
        run_command(&slug, &edit.relay)
    } else {
        format!("ahjo relay export {slug}")
    };
    let summary = match unwired {
        Some(finding) if report.errors.is_empty() => format!("not runnable: {}", finding.message),
        _ => validation_summary(report.errors.len(), report.warnings.len()),
    };
    Ok(RelayValidated {
        node: m.node.clone(),
        valid,
        summary,
        relay_rev: edit.relay.rev,
        relay_etag: edit.etag,
        errors: report.errors,
        warnings: report.warnings,
        next,
    })
}

fn edit(m: &Relays, args: RelayEdit) -> Result<RelayEdited, Error> {
    let id = required(&args.relay, "relay")?;
    let current = m.store.relay_edit(id)?;
    let before = current.relay;
    let before_etag = current.etag.clone();
    if args.rev != before.rev {
        let (slug, at) = (&before.slug, before.rev);
        return Err(Error::new(
            "conflict",
            format!(
                "{slug} changed since: it is at rev {at} and the edit at rev {}; read it again with ahjo relay show {slug} --full",
                args.rev
            ),
        ));
    }
    let precondition = Precondition {
        rev: before.rev,
        etag: args.etag.unwrap_or(current.etag),
    };
    let actor = if args.updated_by.is_empty() {
        "agent:ahjo"
    } else {
        &args.updated_by
    };
    let mut changes = args.changes.0;
    let (edited, added) = if changes.len() == 1 {
        let change = changes.remove(0);
        let created = crate::created_card::CreatedCard::from_change(&change);
        let edited = m.store.patch(id, precondition, change, actor)?;
        let added = created.and_then(|kind| kind.added(&before, &edited.relay));
        (edited, added)
    } else {
        (m.store.patch_batch(id, precondition, changes, actor)?, None)
    };
    if edited.etag != before_etag {
        m.changed();
    }
    let layout = m.store.layout_edit(id)?;
    Ok(RelayEdited {
        layout: layout.layout,
        layout_etag: layout.etag,
        definition: RelayDefinition {
            node: m.node.clone(),
            relay: edited.relay,
            etag: edited.etag,
        },
        added,
    })
}

fn add(
    m: &Relays,
    kind: CommentKind,
    relay: String,
    text: String,
    on: String,
    author: Option<String>,
    etag: Option<String>,
) -> Result<RelayCommentReceipt, Error> {
    let id = required(&relay, "relay")?;
    required(&text, "text")?;
    let current = m.store.comments_edit(id)?;
    let target = comment_target(&m.store.read_relay(id)?, &on)?;
    let patch = CommentPatch::Add {
        kind,
        on: target,
        by: comment_author(author.as_deref()),
        text,
    };
    write(m, id, etag, current, patch)
}

fn reply(m: &Relays, args: RelayReply) -> Result<RelayCommentReceipt, Error> {
    let id = required(&args.relay, "relay")?;
    let comment_id = required(&args.comment_id, "comment_id")?.to_owned();
    let current = m.store.comments_edit(id)?;
    let text = args.text.unwrap_or_default();
    let patch = match (args.reply_id, args.delete) {
        (None, true) => return Err(bad("--delete needs the --reply-id to remove")),
        (Some(reply_id), delete) => {
            // A reply is changed only by whoever wrote it, so they name
            // themselves: no default author stands in for them.
            let by = match args.author.as_deref().map(str::trim) {
                Some(author) if !author.is_empty() => comment_author(Some(author)),
                _ => {
                    return Err(bad(
                        "--author is needed to change or remove a reply: the name you wrote it under",
                    ));
                }
            };
            if delete {
                CommentPatch::Delete {
                    comment_id,
                    reply_id,
                    by,
                }
            } else {
                required(&text, "text")?;
                CommentPatch::Edit {
                    comment_id,
                    reply_id,
                    by,
                    text,
                }
            }
        }
        (None, false) => {
            required(&text, "text")?;
            CommentPatch::Reply {
                comment_id,
                by: comment_author(args.author.as_deref()),
                text,
                resolves: false,
            }
        }
    };
    write(m, id, args.etag, current, patch)
}

fn resolve(m: &Relays, args: RelayResolve) -> Result<RelayCommentReceipt, Error> {
    let id = required(&args.relay, "relay")?;
    required(&args.comment_id, "comment_id")?;
    required(&args.text, "text")?;
    let current = m.store.comments_edit(id)?;
    let patch = CommentPatch::Reply {
        comment_id: args.comment_id,
        by: comment_author(args.author.as_deref()),
        text: args.text,
        resolves: true,
    };
    write(m, id, args.etag, current, patch)
}

fn write(
    m: &Relays,
    id: &str,
    etag: Option<String>,
    current: wire::CommentsEdit,
    patch: CommentPatch,
) -> Result<RelayCommentReceipt, Error> {
    let written = m
        .store
        .patch_comments(id, etag.as_deref().unwrap_or(&current.etag), patch)?;
    if written.edit.etag != current.etag {
        m.changed();
    }
    let comments = written.edit.comments;
    Ok(RelayCommentReceipt {
        node: m.node.clone(),
        comment: comments
            .comment(&written.comment_id)
            .cloned()
            .map(Into::into),
        reply_id: written.reply_id,
        document: CommentsDocument::from_comments(comments, written.edit.etag),
    })
}

fn comment_author(author: Option<&str>) -> String {
    ahjo_relays_contract::actor_from(author.unwrap_or_default())
}

fn edit_layout(m: &Relays, args: LayoutEdit) -> Result<LayoutShown, Error> {
    let id = required(&args.relay, "relay")?;
    if args.change.by_hand.is_some()
        && (args.change.cards.is_none()
            || args.change.wires.is_some()
            || args.change.arrange == Some(true))
    {
        return Err(bad(
            "by_hand goes with cards alone: it says who chose their places",
        ));
    }
    if args.change.arrange == Some(true) {
        return arrange(m, id, args.etag.as_deref());
    }
    let patch = match (args.change.cards, args.change.wires) {
        (Some(nodes), _) if args.change.by_hand == Some(false) => LayoutPatch::Arranged(nodes),
        (Some(nodes), _) => LayoutPatch::Cards(nodes),
        (None, Some(wires)) => LayoutPatch::Wires(wires),
        (None, None) => return Err(bad("layout needs cards, wires or arrange")),
    };
    let current = m.store.layout_edit(id)?;
    patch_layout(m, id, args.etag.as_deref().unwrap_or(&current.etag), patch)
}

fn arrange(m: &Relays, id: &str, etag: Option<&str>) -> Result<LayoutShown, Error> {
    let current = m.store.layout_edit(id)?;
    let relay = m.store.read_relay(id)?;
    let nodes = ahjo_relay_engine::arrange(&relay, &current.layout).cards;
    patch_layout(
        m,
        id,
        etag.unwrap_or(&current.etag),
        LayoutPatch::Arranged(nodes),
    )
}

fn patch_layout(
    m: &Relays,
    id: &str,
    etag: &str,
    patch: LayoutPatch,
) -> Result<LayoutShown, Error> {
    let edited = m.store.patch_layout(id, etag, patch)?;
    m.changed();
    Ok(LayoutShown {
        node: m.node.clone(),
        layout: edited.layout,
        etag: edited.etag,
    })
}

fn delete(m: &Relays, args: RelayDelete) -> Result<RelayDeleted, Error> {
    let id = required(&args.relay, "relay")?;
    let current = m.store.relay_edit(id)?;
    let deletion = m.store.delete_relay(
        id,
        Precondition {
            rev: args.rev.unwrap_or(current.relay.rev),
            etag: args.etag.unwrap_or(current.etag),
        },
    )?;
    m.changed();
    Ok(RelayDeleted {
        node: m.node.clone(),
        deletion,
    })
}

pub(crate) fn bad(error: impl std::fmt::Display) -> Error {
    Error::new("bad_request", error.to_string())
}

pub(super) fn required<'a>(value: &'a str, field: &str) -> Result<&'a str, Error> {
    if value.is_empty() {
        Err(bad(format!("{field} is required")))
    } else {
        Ok(value)
    }
}

/// Runs `operation` on a blocking thread as part of the call: it is told
/// there whether a chat asks.
pub(crate) async fn blocking<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    ahjo_node_kit::mcp::blocking(operation)
        .await
        .map_err(|e| Error::new("internal", e.to_string()))?
}

/// What a comment is on: the relay, a card by id or unique title, a step's
/// seat or port as `Step:Seat` or `Step:Port` (each by id or unique label),
/// or a wire by id or as `From->To`.
fn comment_target(relay: &wire::Relay, target: &str) -> Result<String, Error> {
    let target = target.trim();
    if target.is_empty() || target == wire::ON_RELAY {
        return Ok(wire::ON_RELAY.into());
    }
    let cards = (relay.input_cards.iter().map(|n| (&n.id, &n.title)))
        .chain(relay.steps.iter().map(|n| (&n.id, &n.title)))
        .chain(relay.gates.iter().map(|n| (&n.id, &n.title)))
        .chain(relay.ends.iter().map(|n| (&n.id, &n.title)))
        .chain(relay.limits.iter().map(|n| (&n.id, &n.title)))
        .collect::<Vec<_>>();
    let card = |name: &str| -> Result<String, Error> {
        let name = name.trim();
        if let Some((id, _)) = cards.iter().find(|(id, _)| id.as_str() == name) {
            return Ok((*id).clone());
        }
        match cards
            .iter()
            .filter(|(_, title)| title.as_str() == name)
            .collect::<Vec<_>>()
            .as_slice()
        {
            [(id, _)] => Ok((*id).clone()),
            [] => Err(Error::new(
                "not_found",
                format!("nothing called {name:?} in this relay; relay show names everything"),
            )),
            _ => Err(bad(format!("{name:?} names several; use the id"))),
        }
    };
    if relay.wires.iter().any(|c| c.id == target) {
        return Ok(target.into());
    }
    if let Some((from, to)) = target.split_once("->") {
        let (from, from_port) = from.trim().split_once(':').unwrap_or((from, ""));
        let (from, to) = (card(from)?, card(to)?);
        let wires = (relay.wires.iter())
            .filter(|c| {
                let (a, port) = c.from.split_once(':').unwrap_or((&c.from, ""));
                a == from
                    && c.to.split(':').next() == Some(to.as_str())
                    && (from_port.is_empty() || port == from_port.trim())
            })
            .collect::<Vec<_>>();
        return match wires.as_slice() {
            [one] => Ok(one.id.clone()),
            [] => Err(Error::new("not_found", format!("no wire {target}"))),
            _ => Err(bad(format!(
                "several wires {target}; name the gate's verdict, as Gate:pass->Step"
            ))),
        };
    }
    if let Some((name, part)) = target.split_once(':')
        && card(target).is_err()
    {
        let step_id = card(name)?;
        let step = relay.step(&step_id).ok_or_else(|| {
            bad(format!(
                "{name:?} is not a step; only a step's seats and ports take comments"
            ))
        })?;
        let part = part.trim();
        let parts = (step.seats.iter().map(|seat| (&seat.id, &seat.label)))
            .chain(step.inputs.iter().map(|port| (&port.id, &port.label)))
            .chain(step.outputs.iter().map(|port| (&port.id, &port.label)))
            .collect::<Vec<_>>();
        let named = parts.iter().filter(|(_, label)| label.as_str() == part);
        let id = match parts.iter().find(|(id, _)| id.as_str() == part) {
            Some((id, _)) => (*id).clone(),
            None => match named.collect::<Vec<_>>().as_slice() {
                [(id, _)] => (*id).clone(),
                [] => {
                    return Err(Error::new(
                        "not_found",
                        format!(
                            "{name:?} has no seat or port {part:?}; relay show --full names them"
                        ),
                    ));
                }
                _ => {
                    return Err(bad(format!(
                        "{part:?} names several in {name:?}; use the id"
                    )));
                }
            },
        };
        return Ok(format!("{step_id}:{id}"));
    }
    card(target)
}
fn export_document(m: &Relays, input: ExportRelay) -> Result<ExportedRelay, Error> {
    let document = match (input.relay, input.example) {
        (Some(relay), None) => m.store.export_relay(&relay)?,
        (None, Some(name)) => wire::example(&name)
            .ok_or_else(|| Error::new("not_found", format!("no relay example {name:?}")))?
            .definition
            .into(),
        _ => return Err(bad("give one relay or --example")),
    };
    Ok(ExportedRelay { document })
}

fn apply_document(m: &Relays, input: ApplyRelay) -> Result<AppliedRelay, Error> {
    let applied = m.store.apply_document(&input.document, input.dry_run)?;
    if applied.wrote {
        m.changed();
    }
    let validation = validate(
        &applied.relay,
        &m.store.saved_agents(),
        &Harnesses::from_host(),
    );
    let slug = shell_word(&applied.relay.slug);
    // Valid as relay validate says it: no errors and nothing that keeps
    // it from running, so valid and its run command go together.
    let valid = validation.errors.is_empty()
        && !(validation.warnings.iter())
            .any(|finding| finding.code == wire::Code::RelayNotRunnable);
    let next = if input.dry_run {
        // The same document again, which the command line names.
        "ahjo relay apply".to_owned()
    } else if valid {
        run_command(&slug, &applied.relay)
    } else {
        format!("ahjo relay export {slug}")
    };
    Ok(AppliedRelay {
        relay: applied.relay.slug,
        rev: applied.relay.rev,
        valid,
        assigned_ids: applied.assigned_ids,
        changed: applied.changed,
        validation,
        next,
    })
}

fn admission(e: AdmissionFailure) -> Error {
    match e {
        AdmissionFailure::NotFound(s) => Error::new("not_found", s),
        AdmissionFailure::Conflict => Error::new("conflict", "relay changed"),
        AdmissionFailure::Invalid(s) => bad(s),
        AdmissionFailure::Refused(e) => e,
        AdmissionFailure::Io(e) => Error::new("io", e.to_string()),
        AdmissionFailure::Findings(findings) => Error::new(
            "run_admission_failed",
            format!(
                "run admission failed: {}",
                serde_json::to_string(&findings).unwrap_or_default()
            ),
        ),
    }
}
/// The command that starts a run of a valid relay, with each input it
/// requires to be filled in.
fn run_command(slug: &str, relay: &wire::Relay) -> String {
    let card = relay.input_cards.first();
    let required: Vec<String> = match card.map(|c| &c.inputs) {
        Some(inputs) if !inputs.is_empty() => inputs
            .iter()
            .filter(|input| input.required)
            .map(|input| input.name.clone())
            .collect(),
        _ => vec!["brief".into()],
    };
    if required.is_empty() {
        return format!("ahjo relay run {slug}");
    }
    let values: serde_json::Map<String, Value> = required
        .into_iter()
        .map(|name| (name, json!("...")))
        .collect();
    format!("ahjo relay run {slug} --inputs '{}'", Value::Object(values))
}

/// One line a person reads first: whether the relay can run as it is.
fn validation_summary(errors: usize, warnings: usize) -> String {
    let plural = |n: usize, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    match (errors, warnings) {
        (0, 0) => "valid".into(),
        (0, w) => format!("valid, with {}", plural(w, "warning")),
        (e, 0) => format!("not valid: {}", plural(e, "error")),
        (e, w) => format!(
            "not valid: {} and {}",
            plural(e, "error"),
            plural(w, "warning")
        ),
    }
}

async fn start_run(m: Relays, args: RelayRun) -> Result<RelayStarted, Error> {
    let selector = required(&args.relay, "relay")?;
    if args.from.is_some() && args.input.is_some() {
        return Err(bad("use either --from or --input"));
    }
    if args.rerun_of.is_some() && args.from.is_none() {
        return Err(bad("--rerun-of starts one step again; name it with --from"));
    }
    let edit = m.store.relay_edit(selector)?;
    let relay = edit.relay;
    let stale = args.expected_rev.is_some_and(|rev| rev != relay.rev)
        || args
            .expected_etag
            .as_ref()
            .is_some_and(|etag| !etag.is_empty() && etag != &edit.etag);
    if stale && args.request_id.as_deref().is_none_or(str::is_empty) {
        return Err(Error::new("conflict", "relay changed"));
    }
    // A wrong name is answered with the names there are; --input is the
    // easiest to mistake for an input value.
    let inputs: Vec<String> = relay
        .input_cards
        .iter()
        .flat_map(|c| c.inputs.iter().map(|i| i.name.clone()))
        .collect();
    let pick = |what: &str,
                items: Vec<(&str, &str)>,
                wanted: Option<&str>|
     -> Result<String, Error> {
        let titles: Vec<&str> = items.iter().map(|(_, title)| *title).collect();
        let found: Vec<_> = items
            .iter()
            .filter(|(id, title)| wanted.is_none_or(|w| w == *id || w == *title))
            .collect();
        match found.as_slice() {
            [(id, _)] => Ok((*id).into()),
            [] => {
                let mut message = format!(
                    "no {what} named {:?}; this relay has: {}",
                    wanted.unwrap_or(""),
                    titles.join(", ")
                );
                if what == "Input card" {
                    let names = if inputs.is_empty() {
                        "brief".to_owned()
                    } else {
                        inputs.join(", ")
                    };
                    message.push_str(&format!(
                        ". --input picks an Input card; give input values with --inputs '{{\"name\":\"value\"}}' (this relay takes: {names})"
                    ));
                }
                Err(Error::new("not_found", message))
            }
            _ => Err(bad(format!("{what} is ambiguous; name its id"))),
        }
    };

    let mut request = RunStart {
        relay: selector.into(),
        expected_rev: args.expected_rev.unwrap_or(relay.rev),
        expected_etag: args.expected_etag.unwrap_or(edit.etag),
        actor: args.actor.unwrap_or_else(|| "agent:ahjo".into()),
        cwd: args.cwd.unwrap_or_default(),
        repository: args.repository.unwrap_or_default(),
        base: args.base.unwrap_or_default(),
        keep_sessions: args.keep_sessions,
        request_id: args.request_id.unwrap_or_default(),
        rerun_of: args.rerun_of.unwrap_or_default(),
        known_machines: Some(vec![]),
        inputs: args.inputs,
        context_paths: args.context_paths,
        ..Default::default()
    };
    if let Some(issue) = args.issue.filter(|issue| !issue.is_empty()) {
        request.issue = m.resolver.resolve(&issue).await?.to_string();
    }
    let from_step = args.from.is_some();
    if from_step {
        request.step_id = if stale && !request.request_id.is_empty() {
            args.from.clone().unwrap_or_default()
        } else {
            pick(
                "step",
                relay
                    .steps
                    .iter()
                    .map(|f| (f.id.as_str(), f.title.as_str()))
                    .collect(),
                args.from.as_deref(),
            )?
        };
    } else {
        request.input_card_id = if stale && !request.request_id.is_empty() && args.input.is_some() {
            args.input.clone().unwrap_or_default()
        } else {
            pick(
                "Input card",
                relay
                    .input_cards
                    .iter()
                    .map(|c| (c.id.as_str(), c.title.as_str()))
                    .collect(),
                args.input.as_deref(),
            )?
        };
    }
    let coordinator = m.coordinator.clone();
    let run_id = blocking(move || {
        if from_step {
            coordinator.start_step(request)
        } else {
            coordinator.start_relay(request)
        }
        .map_err(admission)
    })
    .await?;
    Ok(RelayStarted {
        node: m.node,
        run_id,
    })
}
