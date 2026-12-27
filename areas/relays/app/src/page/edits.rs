//! Replays the ordered steps of one undo or redo. Each step is fenced by the
//! version left by the previous one, and a partial write keeps both the
//! completed reverse and the unwritten remainder in the history.
use super::*;
use ahjo_relays_contract::{
    LimitUpdate,
    commands::{LayoutShown, RelayEdit, RelayEdited},
    patch::Changes,
};
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Edit,
    Undo,
    Redo,
}

enum Receipt {
    Board(Box<RelayEdited>),
    Layout(LayoutShown),
}

struct Pending {
    node: String,
    slug: String,
    generation: u64,
    mode: Mode,
    submitted: Option<EditorSnapshot>,
    label: String,
    left: VecDeque<undo::Step>,
    reverses: Vec<undo::Step>,
    wrote: Option<undo::Version>,
}

impl RelaysPage {
    pub(super) fn step_history(&mut self, redo: bool, cx: &mut Context<Self>) {
        if self.is_saving() {
            // It cannot wait as other changes do: were the save refused, it
            // would take back an older step than the one meant.
            let what = if redo { "redo" } else { "undo" };
            let text = format!("Still saving; {what} again once it is saved");
            self.host.toast(&text, cx);
            return;
        }
        if self.unsaved(cx).is_some() {
            self.state.error =
                Some("Save or discard the current draft before undoing or redoing.".into());
            cx.notify();
            return;
        }
        let (Some((node, slug)), Some(relay)) =
            (self.state.selected.clone(), self.state.relay.as_ref())
        else {
            return;
        };
        let version = undo::Version {
            rev: relay.rev,
            layout: self.state.layout_etag.clone(),
        };
        match self.history.take(redo, &version) {
            Ok(Some(entry)) => {
                self.new_change();
                self.writing = true;
                self.history_next(
                    Pending {
                        node,
                        slug,
                        generation: self.generation,
                        mode: if redo { Mode::Redo } else { Mode::Undo },
                        submitted: None,
                        label: entry.label,
                        left: entry.steps.into(),
                        reverses: Vec::new(),
                        wrote: None,
                    },
                    cx,
                );
            }
            Ok(None) => (),
            Err(_) => {
                self.state.error =
                    Some("The relay changed elsewhere; undo history was cleared.".into());
                cx.notify();
            }
        }
    }

    /// Execute the editor's changed fields as one undoable, ordered edit.
    pub(super) fn write_editor_steps(
        &mut self,
        node: String,
        slug: String,
        steps: Vec<undo::Step>,
        submitted: EditorSnapshot,
        cx: &mut Context<Self>,
    ) {
        self.writing = true;
        self.history_next(
            Pending {
                node,
                slug,
                generation: self.generation,
                mode: Mode::Edit,
                submitted: Some(submitted),
                label: "edit card".into(),
                left: steps.into(),
                reverses: Vec::new(),
                wrote: None,
            },
            cx,
        );
    }

    fn history_next(&mut self, mut pending: Pending, cx: &mut Context<Self>) {
        let Some(step) = pending.left.front().cloned() else {
            self.history_finished(pending, None, false, cx);
            return;
        };
        let Some(relay) = self.state.relay.clone() else {
            self.history_finished(
                pending,
                Some("The relay is being read again.".into()),
                false,
                cx,
            );
            return;
        };
        let placed_by = undo::PlacedBy::of(self.state.layout.as_ref().is_some_and(|l| l.by_hand));
        let layout = self
            .state
            .layout
            .as_ref()
            .map(|layout| layout.cards.as_slice())
            .unwrap_or_default();
        let reverse = match undo::inverse(&relay, layout, placed_by, &step) {
            Ok(reverse) => reverse,
            Err(error) => {
                self.history_finished(pending, Some(error), false, cx);
                return;
            }
        };
        let node = NodeId(pending.node.clone());
        let mut patches = Vec::new();
        let asked = match &step {
            undo::Step::Board(patch) => {
                let Some(etag) = self.state.relay_etag.clone() else {
                    self.history_finished(
                        pending,
                        Some("The relay is being read again.".into()),
                        false,
                        cx,
                    );
                    return;
                };
                patches.push((patch.clone(), reverse.clone()));
                if pending.submitted.is_some() {
                    // One drawer save produces independent field edits. Their
                    // reverses all read the same definition before the batch.
                    for step in pending.left.iter().skip(1) {
                        let undo::Step::Board(patch) = step else {
                            break;
                        };
                        match undo::inverse(&relay, layout, placed_by, step) {
                            Ok(reverse) => patches.push((patch.clone(), reverse)),
                            Err(error) => {
                                self.history_finished(pending, Some(error), false, cx);
                                return;
                            }
                        }
                    }
                }
                let edit = board_edit(
                    pending.slug.clone(),
                    patches.iter().map(|(patch, _)| (**patch).clone()).collect(),
                    relay.rev,
                    etag,
                );
                let asked = self.host.call(node, edit, cx);
                cx.background_executor().spawn(async move {
                    asked.await.map(|receipt| Receipt::Board(Box::new(receipt)))
                })
            }
            undo::Step::Layout(nodes, placed_by) => {
                let Some(etag) = self.state.layout_etag.clone() else {
                    self.history_finished(
                        pending,
                        Some("The layout is being read again.".into()),
                        false,
                        cx,
                    );
                    return;
                };
                let asked = self.host.call(
                    node,
                    LayoutEdit {
                        relay: pending.slug.clone(),
                        etag: Some(etag),
                        change: EditLayout {
                            cards: Some(nodes.clone()),
                            by_hand: Some(placed_by.by_hand()),
                            ..Default::default()
                        },
                    },
                    cx,
                );
                cx.background_executor()
                    .spawn(async move { asked.await.map(Receipt::Layout) })
            }
        };
        cx.spawn(async move |this, cx| {
            let answer = asked.await;
            let _ = this.update(cx, |page, cx| {
                if pending.generation != page.generation {
                    return;
                }
                match answer {
                    Ok(Receipt::Board(response)) => {
                        for (patch, reverse) in patches {
                            let reverse = if reverse.is_empty() {
                                undo::answered(&patch, &relay, &response.definition.relay)
                            } else {
                                reverse
                            };
                            pending.reverses.extend(reverse);
                            if let (Some(submitted), Some(editor)) =
                                (&pending.submitted, &mut page.editor)
                                && let Some(base) = &mut editor.baseline
                            {
                                accept_editor_operation(base, submitted, &patch);
                            }
                            pending.left.pop_front();
                        }
                        pending.wrote = Some(undo::Version {
                            rev: response.definition.relay.rev,
                            layout: Some(response.layout_etag.clone()),
                        });
                        page.state.relay_etag = Some(response.definition.etag);
                        page.state.relay = Some(response.definition.relay);
                        page.state.set_layout(response.layout, response.layout_etag);
                    }
                    Ok(Receipt::Layout(response)) => {
                        pending.reverses.extend(reverse);
                        pending.left.pop_front();
                        pending.wrote = Some(undo::Version {
                            rev: relay.rev,
                            layout: Some(response.etag.clone()),
                        });
                        page.state.set_layout(response.layout, response.etag);
                    }
                    Err(error) => {
                        page.history_finished(
                            pending,
                            Some(format!("{}: {}", error.code, error.message)),
                            true,
                            cx,
                        );
                        return;
                    }
                }
                page.history_next(pending, cx);
            });
        })
        .detach();
        cx.notify();
    }

    fn history_finished(
        &mut self,
        pending: Pending,
        error: Option<String>,
        refresh: bool,
        cx: &mut Context<Self>,
    ) {
        let mode = pending.mode;
        keep_written(
            &mut self.history,
            mode,
            pending.label,
            pending.reverses,
            pending.left,
            pending.wrote,
        );
        if mode == Mode::Edit {
            if let Some(error) = &error {
                if let Some(editor) = &mut self.editor {
                    editor.busy = false;
                    editor.error = Some(error.clone());
                }
            } else if let Some(submitted) = pending.submitted {
                let changed_since = self
                    .editor
                    .as_ref()
                    .is_some_and(|editor| self.editor_snapshot(editor, cx) != submitted);
                let keep = self.editor.as_ref().is_some_and(|editor| editor.keep_open);
                if changed_since || keep {
                    if let Some(editor) = &mut self.editor {
                        editor.busy = false;
                        editor.baseline = Some(submitted);
                        // A write that lands answers what the last one lacked.
                        editor.error = None;
                        // Edits typed meanwhile are applied in turn.
                        if changed_since && !keep {
                            editor.error = Some(
                                "Saved the submitted changes. Your newer edits are still here."
                                    .into(),
                            );
                        }
                    }
                    if changed_since && keep {
                        self.apply_soon(cx);
                    }
                } else {
                    self.editor = None;
                }
            }
        }
        // Undo or Redo can take the card open in the editor off the board.
        let open = self.editor.as_ref().map(|editor| editor.id.clone());
        if mode != Mode::Edit && open.is_some_and(|id| !self.on_board(&id)) {
            self.editor = None;
        }
        // Or the port or limit chosen on it.
        if mode != Mode::Edit && self.editor.is_some() {
            self.leave_what_is_gone(cx);
        }
        // An edit's error is told once, beside the edit that caused it.
        self.state.error = None;
        if let Some(error) = error.filter(|_| !(mode == Mode::Edit && self.editor.is_some())) {
            let what = match mode {
                Mode::Edit => "An edit",
                Mode::Undo => "Undo",
                Mode::Redo => "Redo",
            };
            self.say_not_saved(what, &error, None);
        }
        if refresh {
            self.history_refresh(pending.node, pending.slug, pending.generation, cx);
        } else {
            self.writing = false;
            self.staff_picked_meanwhile(cx);
            // Opening another relay would drop what still waits to be saved.
            if mode == Mode::Edit && self.editor.is_none() && !self.writing {
                self.resolve_wanted(cx);
            }
            cx.notify();
        }
    }

    /// A rejected version or an unknown response cannot be trusted. Re-read
    /// both resources without discarding drafts or the partial history; its
    /// version fence refuses the next replay if another writer moved either.
    fn history_refresh(
        &mut self,
        node: String,
        slug: String,
        generation: u64,
        cx: &mut Context<Self>,
    ) {
        let relay = read_definition(&self.host, NodeId(node.clone()), slug.clone(), cx);
        let layout = self.host.call(NodeId(node), LayoutShow { relay: slug }, cx);
        cx.spawn(async move |this, cx| {
            let (relay, layout) = (relay.await, layout.await);
            let _ = this.update(cx, |page, cx| {
                if page.generation != generation {
                    return;
                }
                match relay {
                    Ok(response) => { page.state.relay_etag = Some(response.etag); page.state.relay = Some(response.relay); }
                    Err(_) => { page.state.relay_etag = None; page.state.relay = None; }
                }
                match layout {
                    Ok(response) => page.state.set_layout(response.layout, response.etag),
                    Err(_) => page.state.clear_layout(),
                }
                if page.state.relay.is_none() || page.state.layout.is_none() {
                    page.state.error = Some("Could not reload the relay and layout after the failed edit. Reopen the relay before editing.".into());
                }
                page.writing = false;
                page.staff_picked_meanwhile(cx);
                cx.notify();
            });
        })
        .detach();
    }
}

/// Keep the reverse of what landed and the remaining work independently.
fn keep_written(
    history: &mut undo::History,
    mode: Mode,
    label: String,
    mut reverses: Vec<undo::Step>,
    left: VecDeque<undo::Step>,
    wrote: Option<undo::Version>,
) {
    reverses.reverse();
    let completed = undo::Entry {
        label: label.clone(),
        steps: reverses,
    };
    let unwritten = undo::Entry {
        label,
        steps: left.into(),
    };
    if let Some(version) = wrote {
        history.wrote(version);
    }
    match mode {
        Mode::Edit => history.record(completed),
        Mode::Undo => {
            history.undone(completed);
            history.redone(unwritten);
        }
        Mode::Redo => {
            history.redone(completed);
            history.undone(unwritten);
        }
    }
}

// A multi-operation save may fail after a prefix has landed. Advance only the
// saved portions so the remaining draft can be retried without a false conflict.
fn accept_editor_operation(
    base: &mut EditorSnapshot,
    submitted: &EditorSnapshot,
    patch: &RelayChange,
) {
    let mut accept = |range| base.accept_fields(submitted, range);
    match patch {
        RelayChange::EditStep { .. } => {
            accept(0..2);
            accept(3..7);
        }
        RelayChange::UpdateStep { node: Some(_), .. } => accept(2..3),
        RelayChange::StaffSeat { .. } => accept(10..14),
        RelayChange::UpdatePort { .. } => accept(14..16),
        RelayChange::UpdateLimit(_) => accept(16..22),
        RelayChange::UpdateInputCard(_) => {
            accept(0..3);
            base.inputs = submitted.inputs.clone();
            base.outputs = submitted.outputs.clone();
        }
        RelayChange::UpdateGate(_) => {
            accept(0..3);
            accept(5..6);
            accept(7..10);
        }
        RelayChange::UpdateEnd(_) => {
            accept(0..1);
            accept(2..3);
        }
        _ => (),
    }
}

pub(super) fn board_edit(
    relay: String,
    changes: Vec<RelayChange>,
    rev: i64,
    etag: String,
) -> RelayEdit {
    RelayEdit {
        relay,
        rev,
        changes: Changes(changes),
        updated_by: "user".into(),
        etag: Some(etag),
    }
}

#[cfg(test)]
pub(super) fn assert_board_edit_decodes(patch: RelayChange) {
    let expected = serde_json::to_value(&patch).unwrap();
    let encoded = serde_json::to_vec(&board_edit(
        "draft".into(),
        vec![patch],
        7,
        "version".into(),
    ))
    .unwrap();
    let decoded: RelayEdit = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(decoded.rev, 7);
    assert_eq!(decoded.etag.as_deref(), Some("version"));
    assert_eq!(decoded.updated_by, "user");
    let [received] = decoded.changes.0.as_slice() else {
        panic!("expected one edit");
    };
    assert_eq!(serde_json::to_value(received).unwrap(), expected);
}

pub(super) fn port_patch(
    op: &str,
    id: &str,
    port: Option<&str>,
    label: &str,
    kind: &str,
) -> Result<Option<RelayChange>, String> {
    let step_id = id.into();
    Ok(Some(match op {
        "input" | "output" => RelayChange::AddPort {
            step_id,
            direction: op.into(),
            label: label.into(),
            kind: kind.trim().parse()?,
        },
        "update" => RelayChange::UpdatePort {
            step_id,
            port_id: port.unwrap_or_default().into(),
            label: Some(label.into()),
            kind: Some(kind.trim().parse()?),
        },
        "remove" => RelayChange::RemovePort {
            step_id,
            port_id: port.unwrap_or_default().into(),
        },
        _ => return Ok(None),
    }))
}

pub(super) fn add_limit_patch(target: &str) -> RelayChange {
    RelayChange::CreateLimit {
        title: "Limit".into(),
        scope: target.into(),
        attempts: Some(3),
        seconds: None,
        warn_seconds: None,
        tokens: None,
        when_spent: ahjo_relays_contract::WhenSpent::Fail,
        x: 0,
        y: 0,
    }
}

pub(super) fn delete_limit_patch(id: &str) -> RelayChange {
    RelayChange::DeleteLimit { id: id.into() }
}

pub(super) fn update_limit_patch(
    id: &str,
    title: &str,
    when_spent: &str,
    [attempts, seconds, warn_seconds, tokens]: [&str; 4],
) -> Result<RelayChange, String> {
    let parse = |name: &str, text: &str| {
        let text = text.trim();
        if text.is_empty() {
            Ok(0)
        } else {
            text.parse::<i64>()
                .map_err(|_| format!("{name} must be a whole number"))
        }
    };
    Ok(RelayChange::UpdateLimit(LimitUpdate {
        id: id.into(),
        title: Some(title.into()),
        scope: None,
        attempts: Some(parse("attempts", attempts)?),
        seconds: Some(parse("seconds", seconds)?),
        warn_seconds: Some(parse("warn_seconds", warn_seconds)?),
        tokens: Some(parse("tokens", tokens)?),
        when_spent: Some(when_spent.trim().parse()?),
    }))
}

pub(super) fn step_formation_patch(id: &str, kind: Formation, seat: &str) -> RelayChange {
    RelayChange::SetStepFormation {
        id: id.into(),
        formation: kind,
        keep_seat_id: seat.into(),
        seats: None,
    }
}

pub(super) fn node_patch(id: &str, node: &str) -> RelayChange {
    RelayChange::UpdateStep {
        id: id.into(),
        title: None,
        node: Some(node.into()),
    }
}

pub(super) fn delete_card_patch(kind: EditKind, id: &str) -> RelayChange {
    let id = id.to_owned();
    match kind {
        EditKind::Step => RelayChange::DeleteStep { id },
        EditKind::Input => RelayChange::DeleteInputCard { id },
        EditKind::Gate => RelayChange::DeleteGate { id },
        EditKind::End => RelayChange::DeleteEnd { id },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immediate_board_edits_decode() {
        for patch in [
            step_formation_patch("step", Formation::Peer, "seat"),
            node_patch("step", "device/environment"),
            crate::store::staffing::Staffing {
                agent: "planner".into(),
                harness: ahjo_relays_contract::Harness::ClaudeCode,
                model: "opus".into(),
                effort: ahjo_relays_contract::Effort::High,
            }
            .assign("step", "seat"),
            add_limit_patch("step"),
            delete_limit_patch("limit"),
            update_limit_patch("limit", "Cap", "stop", ["3", "90", "", "200"]).unwrap(),
        ] {
            assert_board_edit_decodes(patch);
        }
        for op in ["input", "output", "update", "remove"] {
            assert_patch_decodes(
                &port_patch(op, "step", Some("port"), "Result", "text")
                    .unwrap()
                    .unwrap(),
            );
        }
        for kind in [
            EditKind::Step,
            EditKind::Input,
            EditKind::Gate,
            EditKind::End,
        ] {
            assert_patch_decodes(&delete_card_patch(kind, "card"));
        }
    }

    #[test]
    fn partial_editor_save_accepts_only_the_operation_that_landed() {
        let mut base = EditorSnapshot {
            fields: vec!["before".into(); 22],
            inputs: vec![],
            outputs: vec![],
        };
        let submitted = EditorSnapshot {
            fields: vec!["after".into(); 22],
            inputs: vec![],
            outputs: vec![],
        };
        accept_editor_operation(
            &mut base,
            &submitted,
            &RelayChange::EditStep {
                id: "step".into(),
                title: String::new(),
                brief: None,
            },
        );
        assert_eq!(base.fields[1], "after");
        assert_eq!(base.fields[2], "before");
        assert_eq!(base.fields[10], "before");
    }
    #[test]
    fn a_partial_undo_keeps_its_completed_reverse_and_unwritten_work() {
        let first = undo::Step::board(RelayChange::Title("first".into()));
        let second = undo::Step::board(RelayChange::Title("second".into()));
        let opposite = undo::Step::board(RelayChange::Title("opposite".into()));
        let mut history = undo::History::default();
        let before = undo::Version {
            rev: 1,
            layout: Some("a".into()),
        };
        let after = undo::Version {
            rev: 2,
            layout: Some("a".into()),
        };
        history.record(undo::Entry {
            label: "change".into(),
            steps: vec![first, second.clone()],
        });
        history.wrote(before.clone());
        history.take(false, &before).unwrap().unwrap();
        keep_written(
            &mut history,
            Mode::Undo,
            "change".into(),
            vec![opposite.clone()],
            VecDeque::from([second.clone()]),
            Some(after.clone()),
        );
        assert_eq!(
            history.take(false, &after).unwrap().unwrap().steps,
            vec![second]
        );
        assert_eq!(
            history.take(true, &after).unwrap().unwrap().steps,
            vec![opposite]
        );
    }
}
