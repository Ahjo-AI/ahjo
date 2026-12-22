//! Revision-checked edits of relay definitions.
use crate::{Error, Store};
use ahjo_relay_model::{
    Edit, GateKind, Layout, LayoutCard, Precondition, Relay, RelayChange, RelayDeletion,
};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use toml_edit::{DocumentMut, value};

pub(crate) fn etag(raw: &str) -> String {
    Sha256::digest(raw.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
pub(crate) fn now() -> Result<String, Error> {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .map_err(|e| Error::new("io", e.to_string()))
}
pub(crate) fn id(prefix: &str) -> Result<String, Error> {
    let mut bytes = [0; 8];
    getrandom::fill(&mut bytes).map_err(|e| Error::new("io", e.to_string()))?;
    Ok(format!(
        "{prefix}_{}",
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    ))
}
fn path(store: &Store, slug: &str) -> PathBuf {
    store
        .root()
        .join("relays")
        .join(format!("{slug}.relay.toml"))
}
fn parse_document(raw: &str) -> Result<DocumentMut, Error> {
    raw.parse()
        .map_err(|e: toml_edit::TomlError| Error::new("invalid_definition", e.to_string()))
}

fn editable_arrays(patch: &RelayChange) -> &'static [&'static str] {
    match patch {
        RelayChange::Title(_) | RelayChange::Prefix(_) => &[],
        RelayChange::UpdateInputCard(_) | RelayChange::CreateInputCard { .. } => &["input_card"],
        RelayChange::CreateStep { .. }
        | RelayChange::SetBrief { .. }
        | RelayChange::ClearBrief { .. }
        | RelayChange::UpdateStep { .. }
        | RelayChange::EditStep { .. }
        | RelayChange::StaffSeat { .. }
        | RelayChange::SwapSeats { .. }
        | RelayChange::MakeLead { .. }
        | RelayChange::SetStepFormation { .. } => &["step"],
        RelayChange::CreateGate { .. } => &["gate"],
        RelayChange::CreateEnd { .. } | RelayChange::UpdateEnd(_) => &["end"],
        RelayChange::CreateLimit { .. } | RelayChange::UpdateLimit(_) => &["limit"],
        RelayChange::SetGateJudge { .. }
        | RelayChange::DetachGateJudge { .. }
        | RelayChange::UpdateGate(_) => &["gate", "wire"],
        RelayChange::AddPort { .. }
        | RelayChange::UpdatePort { .. }
        | RelayChange::RemovePort { .. }
        | RelayChange::RestorePort { .. }
        | RelayChange::CreateWire { .. }
        | RelayChange::MoveWire { .. }
        | RelayChange::DeleteWire { .. } => &["step", "wire"],
        RelayChange::DeleteInputCard { .. } => &["input_card", "wire"],
        RelayChange::DeleteStep { .. } => &["step", "limit", "wire"],
        RelayChange::DeleteGate { .. } => &["gate", "wire"],
        RelayChange::DeleteEnd { .. } => &["end", "wire"],
        RelayChange::DeleteLimit { .. } => &["limit", "wire"],
        RelayChange::RestoreCard { .. } => &["input_card", "step", "gate", "end", "limit", "wire"],
    }
}
pub(crate) fn edit(raw: &str) -> Result<Edit, Error> {
    Ok(Edit {
        relay: Relay::parse(raw)?,
        etag: etag(raw),
    })
}
fn check(precondition: &Precondition, current: &Edit) -> Result<(), Error> {
    if precondition.rev == 0 || precondition.etag.is_empty() {
        return Err(Error::new(
            "precondition_required",
            "revision and ETag are required",
        ));
    }
    if precondition.rev != current.relay.rev || precondition.etag != current.etag {
        return Err(Error::new("conflict", "relay changed"));
    }
    Ok(())
}

impl Store {
    pub fn relay_edit(&self, selector: &str) -> Result<Edit, Error> {
        let slug = self.resolve(selector)?;
        let raw = crate::links::read_definition(&path(self, &slug))?;
        edit(&raw)
    }

    pub fn create_relay(&self, slug: &str, title: &str, actor: &str) -> Result<Edit, Error> {
        self.create_from(DocumentMut::new(), None, slug, title, actor)
    }

    /// A new relay that starts as a copy of one of the
    /// [`crate::EXAMPLES`], under its own id, slug and title.
    pub fn create_example(
        &self,
        slug: &str,
        title: &str,
        example: &str,
        actor: &str,
    ) -> Result<Edit, Error> {
        let example = crate::examples::find(example)?;
        let doc = parse_document(example.definition)?;
        let title = if title.trim().is_empty() {
            example.title
        } else {
            title
        };
        self.create_from(doc, None, slug, title, actor)
    }

    /// A new relay that starts as a copy of relay `source`, placed as it is,
    /// under its own id, slug and title. Its comments, history and runs stay
    /// the source's.
    pub fn copy_relay(
        &self,
        slug: &str,
        title: &str,
        source: &str,
        actor: &str,
    ) -> Result<Edit, Error> {
        let source = self.resolve(source)?;
        // The relay and its layout as they stand together.
        let (raw, laid) = {
            let locks = crate::write::locks(self.root(), &format!("relay:{source}"));
            let _document_guard = locks.document.lock().unwrap_or_else(|e| e.into_inner());
            let laid = match crate::links::read_definition(&self.layout_path(&source)) {
                Ok(raw) => Some(raw),
                Err(error) if error.code == "not_found" => None,
                Err(error) => return Err(error),
            };
            (crate::links::read_definition(&path(self, &source))?, laid)
        };
        let original = Relay::parse(&raw)?;
        refuse_new_user_gates(None, &original)?;
        refuse_new_waiting_limits(None, &original)?;
        let laid = laid.map(|raw| parse_document(&raw)).transpose()?;
        self.create_from(parse_document(&raw)?, laid, slug, title, actor)
    }

    /// Writes `doc` as the new relay `slug`, with `layout` as its own, both
    /// or neither.
    fn create_from(
        &self,
        mut doc: DocumentMut,
        layout: Option<DocumentMut>,
        slug: &str,
        title: &str,
        actor: &str,
    ) -> Result<Edit, Error> {
        crate::store::check_slug(slug)?;
        let locks = crate::write::locks(self.root(), &format!("relay:{slug}"));
        let _reference_guard = locks.references.read().unwrap_or_else(|e| e.into_inner());
        let _document_guard = locks.document.lock().unwrap_or_else(|e| e.into_inner());
        let target = path(self, slug);
        match std::fs::symlink_metadata(&target) {
            Ok(_) => {
                return Err(Error::new("already_exists", "relay already exists"));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (),
            Err(error) => return Err(crate::error::io(error)),
        }
        doc["schema"] = value(ahjo_relay_model::RELAY_SCHEMA);
        doc["id"] = value(id("rel")?);
        doc["slug"] = value(slug);
        doc["title"] = value(if title.trim().is_empty() {
            slug
        } else {
            title.trim()
        });
        crate::write::set(doc.as_table_mut(), "rev", toml_edit::value(1));
        if !actor.trim().is_empty() {
            crate::write::set(
                doc.as_table_mut(),
                "updated_by",
                toml_edit::value(actor.trim()),
            );
        }
        crate::write::set(doc.as_table_mut(), "updated_at", toml_edit::value(now()?));
        let raw = doc.to_string();
        let result = edit(&raw)?;
        crate::relay_history::record(self.root(), slug, &raw)?;
        if let Some(mut layout) = layout {
            let table = layout.as_table_mut();
            crate::write::set(table, "relay_id", value(result.relay.id.as_str()));
            crate::write::set(table, "relay_rev", value(result.relay.rev));
            let layout = layout.to_string();
            crate::write::pair(
                (&target, raw.as_bytes()),
                (&self.layout_path(slug), layout.as_bytes()),
            )
        } else {
            crate::write::atomic(&target, raw.as_bytes())
        }
        .map_err(crate::error::io)?;
        Ok(result)
    }

    pub fn patch(
        &self,
        selector: &str,
        precondition: Precondition,
        patch: RelayChange,
        actor: &str,
    ) -> Result<Edit, Error> {
        self.patch_changes(selector, precondition, [patch], false, actor)
    }

    /// Apply ordered changes under one precondition and publish one revision.
    pub fn patch_batch(
        &self,
        selector: &str,
        precondition: Precondition,
        changes: Vec<RelayChange>,
        actor: &str,
    ) -> Result<Edit, Error> {
        if changes.is_empty() {
            return Err(Error::new(
                "bad_request",
                "changes must contain at least one operation",
            ));
        }
        self.patch_changes(selector, precondition, changes, true, actor)
    }

    fn patch_changes(
        &self,
        selector: &str,
        precondition: Precondition,
        changes: impl IntoIterator<Item = RelayChange>,
        batch: bool,
        actor: &str,
    ) -> Result<Edit, Error> {
        let scope = crate::write::locks(self.root(), "scope");
        let _reference_guard = scope.references.read().unwrap_or_else(|e| e.into_inner());
        let slug = self.resolve(selector)?;
        let locks = crate::write::locks(self.root(), &format!("relay:{slug}"));
        let _document_guard = locks.document.lock().unwrap_or_else(|e| e.into_inner());
        if self.resolve(selector)? != slug {
            return Err(Error::new("conflict", "relay selector changed"));
        }
        let target = path(self, &slug);
        let raw = crate::links::read_definition(&target)?;
        let current = edit(&raw)?;
        check(&precondition, &current)?;
        let mut doc = parse_document(&raw)?;
        let mut relay = current.relay.clone();
        let layout_path = self
            .root()
            .join("layout")
            .join(format!("{slug}.layout.toml"));
        let mut layout = None;
        let mut changed = false;
        for (index, patch) in changes.into_iter().enumerate() {
            let step = || {
                let mut next = doc.clone();
                let effect = apply_change(self, &mut next, &relay, patch)?;
                if matches!(effect, ChangeEffect::Unchanged) {
                    return Ok::<_, Error>(());
                }
                let updated = Relay::parse(&next.to_string())?;
                if !matches!(effect, ChangeEffect::Remove(_)) {
                    check_supported(&relay, &updated)?;
                }
                refuse_new_user_gates(Some(&relay), &updated)?;
                refuse_new_waiting_limits(Some(&relay), &updated)?;
                stage_layout(&mut layout, &layout_path, &updated, effect)?;
                changed = true;
                doc = next;
                relay = updated;
                Ok(())
            };
            step().map_err(|error| {
                if batch {
                    Error::new(
                        error.code.as_str(),
                        format!("change at index {index}: {}", error.message),
                    )
                } else {
                    error
                }
            })?;
        }
        if !changed && !batch {
            return Ok(current);
        }
        crate::write::set(
            doc.as_table_mut(),
            "rev",
            toml_edit::value(current.relay.rev + 1),
        );
        // A change by someone unnamed is not credited to whoever changed it last.
        if actor.is_empty() {
            doc.as_table_mut().remove("updated_by");
        } else {
            crate::write::set(doc.as_table_mut(), "updated_by", toml_edit::value(actor));
        }
        crate::write::set(doc.as_table_mut(), "updated_at", toml_edit::value(now()?));
        let raw = doc.to_string();
        let updated = edit(&raw)?;
        crate::relay_history::record(self.root(), &updated.relay.slug, &raw)?;
        if let Some(mut layout) = layout {
            crate::write::set(layout.as_table_mut(), "relay_rev", value(updated.relay.rev));
            crate::write::set(
                layout.as_table_mut(),
                "updated_at",
                value(updated.relay.updated_at.clone()),
            );
            let layout_raw = layout.to_string();
            Layout::parse(&layout_raw)?;
            crate::write::pair(
                (&target, raw.as_bytes()),
                (&layout_path, layout_raw.as_bytes()),
            )
            .map_err(crate::error::io)?;
        } else {
            crate::write::atomic(&target, raw.as_bytes()).map_err(crate::error::io)?;
        }
        Ok(updated)
    }
}

enum ChangeEffect {
    Unchanged,
    Changed,
    Place(LayoutCard),
    Remove(HashSet<String>),
}

fn apply_change(
    store: &Store,
    doc: &mut DocumentMut,
    relay: &Relay,
    patch: RelayChange,
) -> Result<ChangeEffect, Error> {
    crate::write::table_arrays(doc, editable_arrays(&patch));
    let effect = match patch {
        RelayChange::Title(title) => {
            if relay.title == title {
                return Ok(ChangeEffect::Unchanged);
            }
            let decor = doc["title"].as_value().map(|v| v.decor().clone());
            let mut updated = value(title);
            if let (Some(decor), Some(v)) = (decor, updated.as_value_mut()) {
                *v.decor_mut() = decor;
            }
            doc["title"] = updated;
            ChangeEffect::Changed
        }
        RelayChange::Prefix(prefix) => {
            let prefix = prefix.trim().to_ascii_lowercase();
            if !prefix.is_empty() && !ahjo_relay_model::valid_prefix(&prefix) {
                return Err(Error::new(
                    "invalid_prefix",
                    "a prefix is letters and digits only, at most 24 of them",
                ));
            }
            if relay.prefix == prefix {
                return Ok(ChangeEffect::Unchanged);
            }
            crate::authoring_staff::set(doc.as_table_mut(), "prefix", &prefix);
            ChangeEffect::Changed
        }
        patch @ (RelayChange::SetGateJudge { .. } | RelayChange::DetachGateJudge { .. }) => {
            if !crate::authoring_judge::apply(doc, relay, patch)? {
                return Ok(ChangeEffect::Unchanged);
            }
            ChangeEffect::Changed
        }
        patch @ RelayChange::CreateLimit { .. } => {
            ChangeEffect::Place(crate::authoring_controls::create_limit(doc, relay, patch)?)
        }
        patch @ (RelayChange::UpdateLimit(_)
        | RelayChange::UpdateEnd(_)
        | RelayChange::UpdateGate(_)) => {
            if !crate::authoring_controls::update(doc, relay, patch)? {
                return Ok(ChangeEffect::Unchanged);
            }
            ChangeEffect::Changed
        }
        RelayChange::RestoreCard {
            card,
            wires,
            index,
            x,
            y,
        } => ChangeEffect::Place(crate::authoring_restore::apply(
            doc, relay, card, wires, index, x, y,
        )?),
        patch @ (RelayChange::AddPort { .. }
        | RelayChange::UpdatePort { .. }
        | RelayChange::RemovePort { .. }
        | RelayChange::RestorePort { .. }) => {
            if !crate::authoring_port::apply(doc, relay, patch)? {
                return Ok(ChangeEffect::Unchanged);
            }
            ChangeEffect::Changed
        }
        RelayChange::UpdateInputCard(update) => {
            if !crate::authoring_input::apply(doc, relay, update)? {
                return Ok(ChangeEffect::Unchanged);
            }
            ChangeEffect::Changed
        }
        patch @ (RelayChange::UpdateStep { .. }
        | RelayChange::EditStep { .. }
        | RelayChange::StaffSeat { .. }
        | RelayChange::SwapSeats { .. }
        | RelayChange::MakeLead { .. }
        | RelayChange::SetBrief { .. }
        | RelayChange::ClearBrief { .. }) => {
            if !crate::authoring_staff::apply(doc, relay, &store.saved_agents(), patch)? {
                return Ok(ChangeEffect::Unchanged);
            }
            ChangeEffect::Changed
        }
        patch @ RelayChange::SetStepFormation { .. } => {
            if !crate::authoring_type::apply(doc, relay, patch)? {
                return Ok(ChangeEffect::Unchanged);
            }
            ChangeEffect::Changed
        }
        patch @ (RelayChange::CreateWire { .. }
        | RelayChange::DeleteWire { .. }
        | RelayChange::MoveWire { .. }) => {
            crate::authoring_wire::apply(doc, relay, patch)?;
            ChangeEffect::Changed
        }
        patch @ (RelayChange::DeleteInputCard { .. }
        | RelayChange::DeleteStep { .. }
        | RelayChange::DeleteGate { .. }
        | RelayChange::DeleteEnd { .. }
        | RelayChange::DeleteLimit { .. }) => {
            ChangeEffect::Remove(crate::authoring_delete::apply(doc, relay, patch)?)
        }
        other => ChangeEffect::Place(crate::authoring_create::apply(doc, relay, other)?),
    };
    Ok(effect)
}

/// Nobody can put the user on a gate. An old document may keep the user
/// gates it has, so its other edits still save, but no edit adds one.
pub(crate) fn refuse_new_user_gates(before: Option<&Relay>, after: &Relay) -> Result<(), Error> {
    let had = |id: &str| {
        before.is_some_and(|relay| {
            relay
                .gates
                .iter()
                .any(|gate| gate.id == id && gate.kinds.contains(&GateKind::User))
        })
    };
    let added: Vec<_> = user_gates(after).filter(|id| !had(id)).collect();
    if added.is_empty() {
        return Ok(());
    }
    Err(user_gate_error(&after.slug, &added))
}

/// Nobody waits for a person when a limit is spent. An old document may keep
/// the limits it has that wait, so its other edits still save, but no edit
/// makes a limit wait.
pub(crate) fn refuse_new_waiting_limits(
    before: Option<&Relay>,
    after: &Relay,
) -> Result<(), Error> {
    let had = |id: &str| {
        before.is_some_and(|relay| {
            relay
                .limits
                .iter()
                .any(|limit| limit.id == id && limit.when_spent.waits())
        })
    };
    let added: Vec<_> = waiting_limits(after).filter(|id| !had(id)).collect();
    if added.is_empty() {
        return Ok(());
    }
    Err(waiting_limit_error(after, &added))
}

/// Starting a run refuses any limit that waits for a person, old or new.
pub(crate) fn refuse_waiting_limits(relay: &Relay) -> Result<(), Error> {
    let limits: Vec<_> = waiting_limits(relay).collect();
    if limits.is_empty() {
        return Ok(());
    }
    Err(waiting_limit_error(relay, &limits))
}

fn waiting_limits(relay: &Relay) -> impl Iterator<Item = &str> {
    relay
        .limits
        .iter()
        .filter(|limit| limit.when_spent.waits())
        .map(|limit| limit.id.as_str())
}

fn waiting_limit_error(relay: &Relay, limits: &[&str]) -> Error {
    let names: Vec<_> = limits.iter().map(|id| relay.card_name(id)).collect();
    Error::new(
        "invalid_when_spent",
        format!(
            "relay {:?}: limit {} waits for you when it is spent, and nobody waits for a person. Make it fail the run, or let the best judged attempt go on",
            relay.slug,
            names.join(", ")
        ),
    )
}

/// Starting a run refuses any user gate, old or new.
pub(crate) fn refuse_user_gates(relay: &Relay) -> Result<(), Error> {
    let gates: Vec<_> = user_gates(relay).collect();
    if gates.is_empty() {
        return Ok(());
    }
    Err(user_gate_error(&relay.slug, &gates))
}

/// A run carries the relay as it stood when it started, so editing the
/// relay cannot let it go on: it says to abort the run and start again.
pub(crate) fn refuse_resuming_user_gates(id: &str, relay: &Relay) -> Result<(), Error> {
    let gates: Vec<_> = user_gates(relay).collect();
    if gates.is_empty() {
        return Ok(());
    }
    Err(Error::new(
        "invalid_gate_kind",
        format!(
            "run {id} goes on with relay {:?} as it started, which puts the user on gate {}: nobody can put the user on a gate. Abort the run with ahjo run abort, make the gate a code check or a judge, and start a new run; if the user must decide, end the run with a Desk ask",
            relay.slug,
            gates.join(", ")
        ),
    ))
}

fn user_gates(relay: &Relay) -> impl Iterator<Item = &str> {
    relay
        .gates
        .iter()
        .filter(|gate| gate.kinds.contains(&GateKind::User))
        .map(|gate| gate.id.as_str())
}

fn user_gate_error(slug: &str, gates: &[&str]) -> Error {
    Error::new(
        "invalid_gate_kind",
        format!(
            "relay {slug:?} puts the user on gate {}: nobody can put the user on a gate. Make it a code check or a judge; if the user must decide, end the run with a Desk ask",
            gates.join(", ")
        ),
    )
}

fn check_supported(before: &Relay, after: &Relay) -> Result<(), Error> {
    // A legacy definition may be repaired one unsupported card at a time.
    // Other edits cannot save a relay the runtime cannot execute.
    let old = crate::validate::unsupported(before);
    let unsupported = crate::validate::unsupported(after);
    let repairing = unsupported.len() < old.len()
        && unsupported.iter().all(|finding| {
            old.iter().any(|existing| {
                existing.code == finding.code && existing.card_id == finding.card_id
            })
        });
    if !repairing && let Some(finding) = unsupported.first() {
        return Err(Error::new(finding.code.as_str(), &finding.message));
    }
    Ok(())
}

fn stage_layout(
    layout: &mut Option<DocumentMut>,
    path: &Path,
    relay: &Relay,
    effect: ChangeEffect,
) -> Result<(), Error> {
    if matches!(effect, ChangeEffect::Changed | ChangeEffect::Unchanged) {
        return Ok(());
    }
    if layout.is_none() {
        *layout = match crate::links::read_definition(path) {
            Ok(raw) => {
                if Layout::parse(&raw)?.relay_id != relay.id {
                    return Err(Error::new("conflict", "layout belongs to another relay"));
                }
                Some(parse_document(&raw)?)
            }
            Err(error) if error.code == "not_found" => None,
            Err(error) => return Err(error),
        };
    }
    match effect {
        ChangeEffect::Place(card) => {
            let layout = layout.get_or_insert_with(|| {
                let mut doc = DocumentMut::new();
                doc["schema"] = value(ahjo_relay_model::LAYOUT_SCHEMA);
                doc["relay_id"] = value(relay.id.clone());
                doc
            });
            crate::authoring_create::append(layout, "card", &card)?;
        }
        ChangeEffect::Remove(ids) => {
            if let Some(layout) = layout {
                crate::write::table_arrays(layout, &["card"]);
                crate::authoring_delete::remove(layout, "card", &ids);
            }
        }
        _ => unreachable!(),
    }
    Ok(())
}

impl Store {
    pub fn delete_relay(
        &self,
        selector: &str,
        precondition: Precondition,
    ) -> Result<RelayDeletion, Error> {
        let scope = crate::write::locks(self.root(), "scope");
        let _reference_guard = scope.references.read().unwrap_or_else(|e| e.into_inner());
        let slug = self.resolve(selector)?;
        let locks = crate::write::locks(self.root(), &format!("relay:{slug}"));
        let _document_guard = locks.document.lock().unwrap_or_else(|e| e.into_inner());
        if self.resolve(selector)? != slug {
            return Err(Error::new("conflict", "relay selector changed"));
        }
        let target = path(self, &slug);
        let raw = crate::links::read_definition(&target)?;
        let current = edit(&raw)?;
        check(&precondition, &current)?;
        let archive_id = id("archive")?;
        let comments = self.comments_path(&slug);
        let archived_comments =
            comments.with_file_name(format!("{slug}.comments.toml.deleted-{archive_id}"));
        // Only archive comments that identify this relay. Refuse an
        // unreadable comments file: its ownership cannot safely be inferred
        // from the slug.
        let archive_comments = match crate::links::read_definition(&comments) {
            Ok(raw) => ahjo_relay_model::Comments::parse(&raw)?.relay_id == current.relay.id,
            Err(error) if error.code == "not_found" => false,
            Err(error) => return Err(error),
        };
        let layout = self
            .root()
            .join("layout")
            .join(format!("{slug}.layout.toml"));
        let archived_layout =
            layout.with_file_name(format!("{slug}.layout.toml.deleted-{archive_id}"));
        let archived_relay =
            target.with_file_name(format!("{slug}.relay.toml.deleted-{archive_id}"));
        let mut moves = Vec::new();
        if archive_comments {
            moves.push((comments, archived_comments));
        }
        match std::fs::symlink_metadata(&layout) {
            Ok(_) => moves.push((layout, archived_layout)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
            Err(e) => return Err(crate::error::io(e)),
        }
        // Its history goes with it, so a new relay of the same name starts
        // its own.
        for kept in crate::relay_history::files(self.root(), &slug)? {
            let name = kept.file_name().unwrap_or_default().to_string_lossy();
            let archived = kept.with_file_name(format!("{name}.deleted-{archive_id}"));
            moves.push((kept, archived));
        }
        moves.push((target, archived_relay));
        // Each file's kept copy goes with it, so none is left to be put
        // back over a new relay of the same name (ahjo-pza8).
        let mut copies = Vec::new();
        for (from, to) in &moves {
            copies.extend(crate::write::backup_moves(from, to).map_err(crate::error::io)?);
        }
        moves.extend(copies);
        crate::relay_archives::move_archives(moves)?;
        Ok(RelayDeletion {
            id: current.relay.id,
            slug,
            title: current.relay.title,
            archive_id,
        })
    }
}
