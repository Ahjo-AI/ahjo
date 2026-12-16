use ahjo_relay_engine::Store;
use ahjo_relay_model::{CommentPatch, Precondition, RelayChange};
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(0);
struct Scratch(std::path::PathBuf);
impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir()
            .join(format!(
                "ahjo-97-relay-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ))
            .join("relays");
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        std::fs::remove_dir_all(self.0.parent().unwrap()).unwrap();
    }
}
fn pre(edit: &ahjo_relay_model::Edit) -> Precondition {
    Precondition {
        rev: edit.relay.rev,
        etag: edit.etag.clone(),
    }
}
#[test]
fn revision_and_etag_fence_changes_and_noop() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let created = store.create_relay("work", "Work", "user").unwrap();
    let noop = store
        .patch(
            "work",
            pre(&created),
            RelayChange::Title("Work".into()),
            "user",
        )
        .unwrap();
    assert_eq!(noop.etag, created.etag);
    assert_eq!(noop.relay.rev, 1);
    let changed = store
        .patch(
            "work",
            pre(&created),
            RelayChange::Title("Next".into()),
            "user",
        )
        .unwrap();
    assert_eq!(changed.relay.rev, 2);
    assert_eq!(
        store
            .patch(
                "work",
                pre(&created),
                RelayChange::Title("Stale".into()),
                "user"
            )
            .unwrap_err()
            .code
            .as_str(),
        "conflict"
    );
    assert_eq!(store.read_relay("work").unwrap().title, "Next");
}
#[cfg(unix)]
#[test]
fn edit_preserves_comments_and_the_relay_symlink() {
    use std::os::unix::fs::symlink;
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let created = store.create_relay("work", "Work", "user").unwrap();
    let link = dir.0.join("relays/work.relay.toml");
    let target = dir.0.join("target.toml");
    let text = std::fs::read_to_string(&link)
        .unwrap()
        .replace(
            "title = \"Work\"",
            "# Keep this comment\ntitle = \"Work\" # title comment",
        )
        .replace("rev = 1", "rev = 1 # revision comment");
    std::fs::write(&target, text).unwrap();
    std::fs::remove_file(&link).unwrap();
    symlink("../target.toml", &link).unwrap();
    let before = store.relay_edit("work").unwrap();
    assert_eq!(before.relay.id, created.relay.id);
    store
        .patch(
            "work",
            pre(&before),
            RelayChange::Title("Next".into()),
            "user",
        )
        .unwrap();
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    let saved = std::fs::read_to_string(target).unwrap();
    assert!(saved.contains("# Keep this comment"));
    assert!(saved.contains("title = \"Next\" # title comment"));
    assert!(saved.contains("rev = 2 # revision comment"));
}

#[test]
fn create_nodes_with_default_shapes() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let mut edit = store.create_relay("work", "Work", "user").unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateInputCard {
                title: "Input".into(),
                goal: String::new(),
                files: vec![],
                user_channel: ahjo_relay_model::UserChannel::Unset,
                x: 10,
                y: 20,
            },
            "user",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateStep {
                x: 30,
                y: 40,
                formation: ahjo_relay_model::Formation::Orchestrated,
                title: String::new(),
            },
            "user",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateGate {
                title: "Review".into(),
                x: 50,
                y: 60,
                kinds: vec![],
                criterion: String::new(),
                check: String::new(),
                check_version: String::new(),
                check_value: String::new(),
                files: vec![],
            },
            "user",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateEnd {
                title: String::new(),
                x: 70,
                y: 80,
                outcome: ahjo_relay_model::EndOutcome::Unset,
            },
            "user",
        )
        .unwrap();
    assert_eq!(edit.relay.steps[0].seats.len(), 3);
    assert_eq!(
        edit.relay.gates[0].kinds,
        [ahjo_relay_model::GateKind::Judge]
    );
    assert_eq!(
        edit.relay.ends[0].outcome,
        ahjo_relay_model::EndOutcome::Done
    );
    let step_id = edit.relay.steps[0].id.clone();
    let layout = store.read_layout("work").unwrap().unwrap();
    assert_eq!(layout.cards.len(), 4);
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::DeleteStep {
                id: step_id.clone(),
            },
            "user",
        )
        .unwrap();
    assert!(edit.relay.steps.is_empty());
    assert!(
        !store
            .read_layout("work")
            .unwrap()
            .unwrap()
            .cards
            .iter()
            .any(|node| node.id == step_id)
    );
}

#[test]
fn every_save_is_kept_and_a_deleted_relay_takes_its_history_along() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let made = store.create_relay("work", "Work", "user").unwrap();
    let edit = store
        .patch(
            "work",
            pre(&made),
            RelayChange::CreateEnd {
                title: String::new(),
                outcome: ahjo_relay_model::EndOutcome::Unset,
                x: 1,
                y: 2,
            },
            "agent:planner",
        )
        .unwrap();
    let history = store.relay_history("work").unwrap();
    let revs: Vec<_> = history.iter().map(|m| m.rev).collect();
    assert_eq!(revs, vec![made.relay.rev, edit.relay.rev]);
    assert_eq!(history[1].updated_by, "agent:planner");
    assert!(history[0].ends.is_empty() && history[1].ends.len() == 1);
    store.delete_relay("work", pre(&edit)).unwrap();
    store.create_relay("work", "Work again", "user").unwrap();
    let again = store.relay_history("work").unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].title, "Work again");
}

#[test]
fn delete_archives_relay_layout_and_its_own_comments() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("work", "Work", "user").unwrap();
    let edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateEnd {
                title: String::new(),
                outcome: ahjo_relay_model::EndOutcome::Unset,
                x: 1,
                y: 2,
            },
            "user",
        )
        .unwrap();
    let saved_comments = store
        .patch_comments(
            "work",
            "*",
            CommentPatch::Add {
                kind: ahjo_relay_model::CommentKind::Change,
                on: "relay".into(),
                by: "user".into(),
                text: "preserved".into(),
            },
        )
        .unwrap()
        .edit;
    let removed = store.delete_relay("work", pre(&edit)).unwrap();
    assert!(store.list_relays().unwrap().is_empty());
    assert!(
        dir.0
            .join(format!(
                "relays/work.relay.toml.deleted-{}",
                removed.archive_id
            ))
            .exists()
    );
    assert!(
        dir.0
            .join(format!(
                "layout/work.layout.toml.deleted-{}",
                removed.archive_id
            ))
            .exists()
    );
    assert!(!dir.0.join("comments/work.comments.toml").exists());
    let archived_comments = std::fs::read_to_string(dir.0.join(format!(
        "comments/work.comments.toml.deleted-{}",
        removed.archive_id
    )))
    .unwrap();
    let archived_comments = ahjo_relay_model::Comments::parse(&archived_comments).unwrap();
    assert_eq!(archived_comments, saved_comments.comments);
}

#[test]
fn join_creates_a_new_input_and_refusals_do_not_edit() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let mut edit = store.create_relay("join", "Join", "").unwrap();
    for name in ["One", "Two", "Target"] {
        edit = store
            .patch(
                "join",
                pre(&edit),
                RelayChange::CreateStep {
                    formation: ahjo_relay_model::Formation::Solo,
                    title: name.into(),
                    x: 0,
                    y: 0,
                },
                "",
            )
            .unwrap();
    }
    let source = |i: usize| {
        format!(
            "{}:{}",
            edit.relay.steps[i].id, edit.relay.steps[i].outputs[0].id
        )
    };
    let first = source(0);
    let second = source(1);
    let to = format!(
        "{}:{}",
        edit.relay.steps[2].id, edit.relay.steps[2].inputs[0].id
    );
    edit = store
        .patch(
            "join",
            pre(&edit),
            RelayChange::CreateWire {
                id: String::new(),
                from: first.clone(),
                to: to.clone(),
                join_if_occupied: false,
            },
            "",
        )
        .unwrap();
    let old = edit.etag.clone();
    let error = store
        .patch(
            "join",
            pre(&edit),
            RelayChange::CreateWire {
                id: String::new(),
                from: second.clone(),
                to: to.clone(),
                join_if_occupied: false,
            },
            "",
        )
        .unwrap_err();
    assert_eq!(error.code.as_str(), "input_occupied");
    assert_eq!(store.relay_edit("join").unwrap().etag, old);
    edit = store
        .patch(
            "join",
            pre(&edit),
            RelayChange::CreateWire {
                id: String::new(),
                from: second,
                to: to.clone(),
                join_if_occupied: true,
            },
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.steps[2].inputs.len(), 2);
    assert_ne!(edit.relay.wires[1].to, to);
    edit = store
        .patch(
            "join",
            pre(&edit),
            RelayChange::DeleteWire { from: first, to },
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.wires.len(), 1);
}

#[test]
fn replies_are_author_owned_and_noops_keep_the_etag() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    store.create_relay("work", "Work", "").unwrap();
    let created = store
        .patch_comments(
            "work",
            "*",
            CommentPatch::Add {
                kind: ahjo_relay_model::CommentKind::Change,
                on: "relay".into(),
                by: "user".into(),
                text: "hello".into(),
            },
        )
        .unwrap()
        .edit;
    let comment = created.comments.comments[0].id.clone();
    let id = created.comments.comments[0].replies[0].id.clone();
    let stale = store
        .patch_comments(
            "work",
            "*",
            CommentPatch::Delete {
                comment_id: comment.clone(),
                by: "user".into(),
                reply_id: id.clone(),
            },
        )
        .unwrap_err();
    assert_eq!(stale.code.as_str(), "conflict");
    let wrong = store
        .patch_comments(
            "work",
            &created.etag,
            CommentPatch::Delete {
                comment_id: comment.clone(),
                by: "agent:other".into(),
                reply_id: id.clone(),
            },
        )
        .unwrap_err();
    assert_eq!(wrong.code.as_str(), "comment_author_mismatch");
    let noop = store
        .patch_comments(
            "work",
            &created.etag,
            CommentPatch::Edit {
                comment_id: comment.clone(),
                by: "user".into(),
                reply_id: id.clone(),
                text: "hello".into(),
            },
        )
        .unwrap()
        .edit;
    assert_eq!(noop.etag, created.etag);
    let deleted = store
        .patch_comments(
            "work",
            &noop.etag,
            CommentPatch::Delete {
                comment_id: comment.clone(),
                by: "user".into(),
                reply_id: id,
            },
        )
        .unwrap()
        .edit;
    assert!(deleted.comments.comments.is_empty());
    assert_eq!(deleted.comments.rev, 2);
}

#[test]
fn layout_changes_are_etag_checked_and_keep_other_layers() {
    use ahjo_relay_model::{LayoutCard, LayoutPatch, LayoutWire};
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    store.create_relay("work", "Work", "").unwrap();
    assert_eq!(
        store
            .patch_layout("work", "*", LayoutPatch::Wires(vec![]))
            .unwrap_err()
            .code
            .as_str(),
        "not_found"
    );
    assert_eq!(
        store
            .patch_layout("work", "stale", LayoutPatch::Cards(vec![]))
            .unwrap_err()
            .code
            .as_str(),
        "not_found"
    );
    assert_eq!(
        store
            .patch_layout("work", "stale", LayoutPatch::Wires(vec![]))
            .unwrap_err()
            .code
            .as_str(),
        "not_found"
    );
    let nodes = store
        .patch_layout(
            "work",
            "*",
            LayoutPatch::Cards(vec![LayoutCard {
                id: "fmn_work".into(),
                x: 14,
                y: 28,
            }]),
        )
        .unwrap();
    let edges = store
        .patch_layout(
            "work",
            &nodes.etag,
            LayoutPatch::Wires(vec![LayoutWire {
                id: "edge_a".into(),
                lane: "top".into(),
            }]),
        )
        .unwrap();
    assert_eq!(edges.layout.cards[0].x, 14);
    assert_eq!(edges.layout.wires[0].lane, "top");
    // Places set by hand are recorded as such, and a lane does not change
    // that; Arrange's own are not.
    assert!(nodes.layout.by_hand && edges.layout.by_hand);
    let arranged = store
        .patch_layout("work", &edges.etag, LayoutPatch::Arranged(vec![]))
        .unwrap();
    assert!(!arranged.layout.by_hand);
    assert_eq!(
        store
            .patch_layout("work", &nodes.etag, LayoutPatch::Cards(vec![]))
            .unwrap_err()
            .code
            .as_str(),
        "conflict"
    );
}

#[test]
fn type_changes_require_an_explicit_choice_before_dropping_staffed_seats() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("work", "Work", "").unwrap();
    let mut edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateStep {
                formation: ahjo_relay_model::Formation::Orchestrated,
                title: "Team".into(),
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    let step = edit.relay.steps[0].clone();
    let mut seats = step.seats.clone();
    for seat in &mut seats {
        seat.harness = ahjo_relay_model::Harness::ClaudeCode;
        seat.effort = ahjo_relay_model::Effort::Medium;
    }
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::SetStepFormation {
                id: step.id.clone(),
                formation: ahjo_relay_model::Formation::Orchestrated,
                keep_seat_id: String::new(),
                seats: Some(seats.clone()),
            },
            "",
        )
        .unwrap();
    let error = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::SetStepFormation {
                id: step.id.clone(),
                formation: ahjo_relay_model::Formation::Solo,
                keep_seat_id: String::new(),
                seats: None,
            },
            "",
        )
        .unwrap_err();
    assert_eq!(error.code.as_str(), "seat_choice_required");
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::SetStepFormation {
                id: step.id,
                formation: ahjo_relay_model::Formation::Solo,
                keep_seat_id: seats[1].id.clone(),
                seats: None,
            },
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.steps[0].seats[0].id, seats[1].id);
}

#[test]
fn staffing_is_validated_and_repeated_assignment_is_a_noop() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("work", "Work", "").unwrap();
    let mut edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateStep {
                formation: ahjo_relay_model::Formation::Solo,
                title: "Agent".into(),
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    let step = &edit.relay.steps[0];
    let (step_id, seat_id) = (step.id.clone(), step.seats[0].id.clone());
    let assignment = || RelayChange::StaffSeat {
        step_id: step_id.clone(),
        seat_id: seat_id.clone(),
        agent: "builder".into(),
        harness: ahjo_relay_model::Harness::ClaudeCode,
        model: String::new(),
        effort: ahjo_relay_model::Effort::Medium,
    };
    edit = store.patch("work", pre(&edit), assignment(), "").unwrap();
    assert_eq!(edit.relay.steps[0].seats[0].agent, "builder");
    let repeated = store.patch("work", pre(&edit), assignment(), "").unwrap();
    assert_eq!(repeated.etag, edit.etag);
    let bad = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::StaffSeat {
                step_id,
                seat_id,
                agent: String::new(),
                harness: ahjo_relay_model::Harness::ClaudeCode,
                model: String::new(),
                effort: ahjo_relay_model::Effort::Ultra,
            },
            "",
        )
        .unwrap_err();
    assert_eq!(bad.code.as_str(), "invalid_seat_settings");
}

#[test]
fn arrange_follows_delivery_and_puts_the_judge_under_its_gate() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/parity");
    let relay = Store::new(path).read_relay("delivery").unwrap();
    let result = ahjo_relay_engine::arrange(&relay, &Default::default());
    let node = |id: &str| result.cards.iter().find(|node| node.id == id).unwrap();
    let ids = [
        "mis_delivery",
        "fmn_plan",
        "fmn_beads",
        "gate_beads_review",
        "fmn_execution",
        "fmn_final_review",
        "end_delivered",
    ];
    for pair in ids.windows(2) {
        let (a, b) = (node(pair[0]), node(pair[1]));
        assert!(
            b.y > a.y || (b.y == a.y && b.x > a.x),
            "{} -> {}",
            pair[0],
            pair[1]
        );
    }
    assert_eq!(node("fmn_beads_reviewer").x, node("gate_beads_review").x);
    assert!(node("fmn_beads_reviewer").y > node("gate_beads_review").y);
}

#[test]
fn input_card_updates_validate_declarations_and_preserve_identity() {
    use ahjo_relay_model::{InputCardUpdate, RelayInput, RelayOutput};
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("work", "Work", "").unwrap();
    let mut edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateInputCard {
                title: "Input".into(),
                goal: String::new(),
                files: vec![],
                user_channel: ahjo_relay_model::UserChannel::Unset,
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    let id = edit.relay.input_cards[0].id.clone();
    let update = InputCardUpdate {
        id: id.clone(),
        inputs: Some(vec![RelayInput {
            name: "change".into(),
            kind: ahjo_relay_model::PortKind::Unset,
            required: true,
            ..Default::default()
        }]),
        outputs: Some(vec![RelayOutput {
            name: "report".into(),
            kind: ahjo_relay_model::PortKind::File,
            from: "step:output".into(),
            ..Default::default()
        }]),
        ..Default::default()
    };
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::UpdateInputCard(update.clone()),
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.input_cards[0].id, id);
    assert_eq!(
        edit.relay.input_cards[0].inputs[0].kind,
        ahjo_relay_model::PortKind::Text
    );
    assert_eq!(
        store
            .patch("work", pre(&edit), RelayChange::UpdateInputCard(update), "")
            .unwrap()
            .etag,
        edit.etag
    );
    let invalid = InputCardUpdate {
        id,
        outputs: Some(vec![RelayOutput {
            name: "Bad".into(),
            ..Default::default()
        }]),
        ..Default::default()
    };
    assert_eq!(
        store
            .patch(
                "work",
                pre(&edit),
                RelayChange::UpdateInputCard(invalid),
                ""
            )
            .unwrap_err()
            .code
            .as_str(),
        "invalid_relay_output"
    );
}

#[test]
fn deleted_node_and_port_restore_their_identities_and_wires() {
    use ahjo_relay_model::RestoredCard;
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let mut edit = store.create_relay("work", "Work", "").unwrap();
    for title in ["A", "B"] {
        edit = store
            .patch(
                "work",
                pre(&edit),
                RelayChange::CreateStep {
                    formation: ahjo_relay_model::Formation::Solo,
                    title: title.into(),
                    x: 0,
                    y: 0,
                },
                "",
            )
            .unwrap();
    }
    let first = edit.relay.steps[0].clone();
    let second = edit.relay.steps[1].clone();
    let from = format!("{}:{}", first.id, first.outputs[0].id);
    let to = format!("{}:{}", second.id, second.inputs[0].id);
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateWire {
                id: String::new(),
                from: from.clone(),
                to: to.clone(),
                join_if_occupied: false,
            },
            "",
        )
        .unwrap();
    let wire = edit.relay.wires[0].clone();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::RemovePort {
                step_id: first.id.clone(),
                port_id: first.outputs[0].id.clone(),
            },
            "",
        )
        .unwrap();
    assert!(edit.relay.wires.is_empty());
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::RestorePort {
                step_id: first.id.clone(),
                direction: "output".into(),
                port: first.outputs[0].clone(),
                index: Some(0),
                wires: vec![wire.clone()],
            },
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.wires[0], wire);
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::DeleteStep {
                id: first.id.clone(),
            },
            "",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::RestoreCard {
                card: RestoredCard::Step(first.clone()),
                wires: vec![wire.clone()],
                index: Some(0),
                x: 10,
                y: 20,
            },
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.steps[0], first);
    assert_eq!(edit.relay.wires[0], wire);
}

#[test]
fn judge_and_limit_edits_use_the_same_revision_path() {
    use ahjo_relay_model::{GateUpdate, LimitUpdate};
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let mut edit = store.create_relay("work", "Work", "").unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateStep {
                formation: ahjo_relay_model::Formation::Solo,
                title: "Judge".into(),
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateGate {
                title: "Review".into(),
                kinds: vec![],
                criterion: String::new(),
                check: String::new(),
                check_version: String::new(),
                check_value: String::new(),
                files: vec![],
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    let judge = edit.relay.steps[0].id.clone();
    let gate = edit.relay.gates[0].id.clone();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::SetGateJudge {
                gate_id: gate.clone(),
                chain: vec![judge.clone()],
            },
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.wires.len(), 2);
    let repeated = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::SetGateJudge {
                gate_id: gate.clone(),
                chain: vec![judge.clone()],
            },
            "",
        )
        .unwrap();
    assert_eq!(repeated.etag, edit.etag);
    // Nobody can put the user on a gate, so a judge-only gate keeps its
    // judge until something else decides it.
    let alone = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::DetachGateJudge {
                gate_id: gate.clone(),
            },
            "",
        )
        .unwrap_err();
    assert_eq!(alone.code.as_str(), "invalid_gate_kind");
    assert!(alone.message.contains("\"work\""), "{}", alone.message);
    assert!(alone.message.contains("Desk ask"), "{}", alone.message);
    let kept = store.relay_edit("work").unwrap();
    assert_eq!(kept.etag, edit.etag);
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::UpdateGate(GateUpdate {
                id: gate.clone(),
                kinds: Some(vec![
                    ahjo_relay_model::GateKind::Code,
                    ahjo_relay_model::GateKind::Judge,
                ]),
                ..Default::default()
            }),
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.wires.len(), 2);
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::DetachGateJudge {
                gate_id: gate.clone(),
            },
            "",
        )
        .unwrap();
    assert!(edit.relay.wires.is_empty());
    assert_eq!(
        edit.relay.gates[0].kinds,
        [ahjo_relay_model::GateKind::Code]
    );
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::UpdateGate(GateUpdate {
                id: gate,
                criterion: Some("Review it".into()),
                ..Default::default()
            }),
            "",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateLimit {
                title: String::new(),
                scope: judge,
                attempts: Some(3),
                seconds: None,
                warn_seconds: None,
                tokens: None,
                when_spent: ahjo_relay_model::WhenSpent::Unset,
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    let limit = edit.relay.limits[0].id.clone();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::UpdateLimit(LimitUpdate {
                id: limit,
                attempts: Some(0),
                ..Default::default()
            }),
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.limits[0].attempts, None);
}

#[test]
fn concurrent_relay_edits_from_distinct_stores_do_not_both_win() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let original = store.create_relay("work", "Work", "").unwrap();
    let results = std::thread::scope(|scope| {
        let mut handles = Vec::new();
        for title in ["One", "Two"] {
            let store = Store::new(&dir.0);
            let precondition = pre(&original);
            handles.push(scope.spawn(move || {
                store.patch("work", precondition, RelayChange::Title(title.into()), "")
            }));
        }
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| r.as_ref().is_err_and(|e| e.code.as_str() == "conflict"))
            .count(),
        1
    );
}

#[cfg(unix)]
#[test]
fn node_create_does_not_publish_relay_if_layout_cannot_be_staged() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let before = store.create_relay("work", "Work", "").unwrap();
    let layout = dir.0.join("layout");
    std::fs::create_dir(&layout).unwrap();
    std::fs::set_permissions(&layout, std::fs::Permissions::from_mode(0o500)).unwrap();
    let probe = layout.join("write-probe");
    if std::fs::write(&probe, b"probe").is_ok() {
        std::fs::remove_file(probe).unwrap();
        std::fs::set_permissions(&layout, std::fs::Permissions::from_mode(0o700)).unwrap();
        return;
    }
    let result = store.patch(
        "work",
        pre(&before),
        RelayChange::CreateEnd {
            title: String::new(),
            outcome: ahjo_relay_model::EndOutcome::Unset,
            x: 0,
            y: 0,
        },
        "",
    );
    std::fs::set_permissions(&layout, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(result.is_err());
    assert_eq!(store.relay_edit("work").unwrap().etag, before.etag);
}

#[test]
fn removing_code_kind_clears_check_and_relative_files_are_refused() {
    use ahjo_relay_model::GateUpdate;
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("work", "Work", "").unwrap();
    let mut edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateGate {
                title: "Review".into(),
                kinds: vec![ahjo_relay_model::GateKind::Code],
                criterion: String::new(),
                check: "output_contains".into(),
                check_version: "1".into(),
                check_value: "ok".into(),
                files: vec![],
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    let gate = edit.relay.gates[0].id.clone();
    let invalid = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::UpdateGate(GateUpdate {
                id: gate.clone(),
                files: Some(vec!["relative.md".into()]),
                ..Default::default()
            }),
            "",
        )
        .unwrap_err();
    assert_eq!(invalid.code.as_str(), "relative_file_reference");
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::UpdateGate(GateUpdate {
                id: gate,
                kinds: Some(vec![ahjo_relay_model::GateKind::Judge]),
                ..Default::default()
            }),
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.gates[0].check, "");
    assert_eq!(edit.relay.gates[0].check_version, "");
}

#[test]
fn free_layout_position_accounts_for_saved_and_fallback_nodes() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let mut edit = store.create_relay("work", "Work", "").unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateStep {
                formation: ahjo_relay_model::Formation::Solo,
                title: "A".into(),
                x: 112,
                y: 112,
            },
            "",
        )
        .unwrap();
    let free = store.find_free_layout_position("work", 112, 112).unwrap();
    assert_eq!((free.x, free.y), (448, 112));
    assert_eq!(edit.relay.steps.len(), 1);
}

#[test]
fn rewire_join_undo_removes_only_its_extra_port_and_keeps_wire_id() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let mut edit = store.create_relay("work", "Work", "").unwrap();
    for title in ["A", "B", "Target", "Other"] {
        edit = store
            .patch(
                "work",
                pre(&edit),
                RelayChange::CreateStep {
                    formation: ahjo_relay_model::Formation::Solo,
                    title: title.into(),
                    x: 0,
                    y: 0,
                },
                "",
            )
            .unwrap();
    }
    let endpoint = |n: usize, out: bool| {
        let f = &edit.relay.steps[n];
        format!(
            "{}:{}",
            f.id,
            if out {
                &f.outputs[0].id
            } else {
                &f.inputs[0].id
            }
        )
    };
    let (a, b, target, other) = (
        endpoint(0, true),
        endpoint(1, true),
        endpoint(2, false),
        endpoint(3, false),
    );
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateWire {
                id: String::new(),
                from: a,
                to: target.clone(),
                join_if_occupied: false,
            },
            "",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateWire {
                id: String::new(),
                from: b.clone(),
                to: target,
                join_if_occupied: true,
            },
            "",
        )
        .unwrap();
    let joined = edit.relay.wires[1].clone();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::MoveWire {
                from: b,
                previous_to: joined.to.clone(),
                to: other,
                join_if_occupied: false,
                remove_previous_input: true,
            },
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.steps[2].inputs.len(), 1);
    assert!(edit.relay.wires.iter().any(|c| c.id == joined.id));
}

#[test]
fn restored_node_allocates_new_wire_id_when_original_is_taken() {
    use ahjo_relay_model::RestoredCard;
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let mut edit = store.create_relay("work", "Work", "").unwrap();
    for title in ["A", "B", "Target", "Other"] {
        edit = store
            .patch(
                "work",
                pre(&edit),
                RelayChange::CreateStep {
                    formation: ahjo_relay_model::Formation::Solo,
                    title: title.into(),
                    x: 0,
                    y: 0,
                },
                "",
            )
            .unwrap();
    }
    let b = edit.relay.steps[1].clone();
    let output = |n: usize| {
        format!(
            "{}:{}",
            edit.relay.steps[n].id, edit.relay.steps[n].outputs[0].id
        )
    };
    let input = |n: usize| {
        format!(
            "{}:{}",
            edit.relay.steps[n].id, edit.relay.steps[n].inputs[0].id
        )
    };
    let (a_out, b_out, target_in, other_in) = (output(0), output(1), input(2), input(3));
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateWire {
                id: "edge_original".into(),
                from: b_out,
                to: target_in,
                join_if_occupied: false,
            },
            "",
        )
        .unwrap();
    let original = edit.relay.wires[0].clone();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::DeleteStep { id: b.id.clone() },
            "",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateWire {
                id: "edge_original".into(),
                from: a_out,
                to: other_in,
                join_if_occupied: false,
            },
            "",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::RestoreCard {
                card: RestoredCard::Step(b.clone()),
                wires: vec![original.clone()],
                index: Some(1),
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    let restored = edit
        .relay
        .wires
        .iter()
        .find(|c| c.from == original.from && c.to == original.to)
        .unwrap();
    assert_ne!(restored.id, original.id);
    assert!(edit.relay.wires.iter().any(|c| c.id == original.id));
}

#[test]
fn placement_has_no_ceiling_and_refuses_a_foreign_layout() {
    use ahjo_relay_engine::free_layout_position;
    use ahjo_relay_model::{Layout, LayoutCard, Relay, Step};
    let mut relay = Relay {
        id: "msn_work".into(),
        ..Default::default()
    };
    let mut layout = Layout {
        schema: ahjo_relay_model::LAYOUT_SCHEMA,
        relay_id: relay.id.clone(),
        ..Default::default()
    };
    // Far more cards than the old bounded search could step past: the
    // place found is the first free one, beside the last of them.
    let (mut x, mut y) = (112, 112);
    for index in 0..57 {
        let id = format!("f{index}");
        relay.steps.push(Step {
            id: id.clone(),
            ..Default::default()
        });
        layout.cards.push(LayoutCard { id, x, y });
        x += 336;
        if x > 1900 {
            x = 112;
            y += 336;
        }
    }
    let free = free_layout_position(&relay, Some(&layout), 112, 112).unwrap();
    assert_eq!((free.x, free.y), (112 + 336 * 3, 112 + 336 * 9));
    layout.relay_id = "other".into();
    assert_eq!(
        free_layout_position(&relay, Some(&layout), 0, 0)
            .unwrap_err()
            .code
            .as_str(),
        "conflict"
    );
}

#[test]
fn each_node_kind_round_trips_through_delete_and_restore() {
    use ahjo_relay_model::RestoredCard;
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let mut edit = store.create_relay("work", "Work", "").unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateInputCard {
                title: "Input".into(),
                goal: "Do it".into(),
                files: vec![],
                user_channel: ahjo_relay_model::UserChannel::Session,
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateGate {
                title: "Check".into(),
                kinds: vec![ahjo_relay_model::GateKind::Judge],
                criterion: "Confirm".into(),
                check: String::new(),
                check_version: String::new(),
                check_value: String::new(),
                files: vec![],
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateEnd {
                title: "Done".into(),
                outcome: ahjo_relay_model::EndOutcome::Done,
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateLimit {
                title: "Cap".into(),
                scope: edit.relay.input_cards[0].id.clone(),
                attempts: Some(3),
                seconds: None,
                warn_seconds: None,
                tokens: None,
                when_spent: ahjo_relay_model::WhenSpent::Unset,
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    let nodes = [
        RestoredCard::InputCard(edit.relay.input_cards[0].clone()),
        RestoredCard::Gate(edit.relay.gates[0].clone()),
        RestoredCard::End(edit.relay.ends[0].clone()),
        RestoredCard::Limit(edit.relay.limits[0].clone()),
    ];
    for node in nodes {
        let delete = match &node {
            RestoredCard::InputCard(n) => RelayChange::DeleteInputCard { id: n.id.clone() },
            RestoredCard::Gate(n) => RelayChange::DeleteGate { id: n.id.clone() },
            RestoredCard::End(n) => RelayChange::DeleteEnd { id: n.id.clone() },
            RestoredCard::Limit(n) => RelayChange::DeleteLimit { id: n.id.clone() },
            RestoredCard::Step(_) => unreachable!(),
        };
        let before = edit.relay.clone();
        edit = store.patch("work", pre(&edit), delete, "").unwrap();
        edit = store
            .patch(
                "work",
                pre(&edit),
                RelayChange::RestoreCard {
                    card: node,
                    wires: vec![],
                    index: Some(0),
                    x: 0,
                    y: 0,
                },
                "",
            )
            .unwrap();
        assert_eq!(edit.relay.input_cards, before.input_cards);
        assert_eq!(edit.relay.gates, before.gates);
        assert_eq!(edit.relay.ends, before.ends);
        assert_eq!(edit.relay.limits, before.limits);
    }
}

#[test]
fn invalid_restore_leaves_relay_and_layout_untouched() {
    use ahjo_relay_model::{RestoredCard, Seat, Step};
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("work", "Work", "").unwrap();
    let bad = Step {
        id: "fmn_bad".into(),
        formation: ahjo_relay_model::Formation::Peer,
        seats: vec![Seat {
            id: "only".into(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let err = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::RestoreCard {
                card: RestoredCard::Step(bad),
                wires: vec![],
                index: None,
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap_err();
    assert_eq!(err.code.as_str(), "invalid_card_restore");
    assert_eq!(store.relay_edit("work").unwrap().etag, edit.etag);
    assert!(store.read_layout("work").unwrap().is_none());
}

#[cfg(unix)]
#[test]
fn new_relay_artifacts_are_shared_group_writable() {
    use std::os::unix::fs::PermissionsExt;
    let dir = Scratch::new();
    Store::new(&dir.0).create_relay("work", "Work", "").unwrap();
    let relays = dir.0.join("relays");
    assert_eq!(
        std::fs::metadata(relays.join("work.relay.toml"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o660
    );
    assert_eq!(
        std::fs::metadata(relays).unwrap().permissions().mode() & 0o7777,
        0o2770
    );
}

#[test]
fn gate_fail_feedback_can_share_an_occupied_input_without_a_join() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let mut edit = store.create_relay("work", "Work", "").unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateInputCard {
                title: "Input".into(),
                goal: String::new(),
                files: vec![],
                user_channel: ahjo_relay_model::UserChannel::Unset,
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateStep {
                formation: ahjo_relay_model::Formation::Solo,
                title: "Worker".into(),
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateGate {
                title: "Review".into(),
                kinds: vec![ahjo_relay_model::GateKind::Judge],
                criterion: String::new(),
                check: String::new(),
                check_version: String::new(),
                check_value: String::new(),
                files: vec![],
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    let input = format!("{}:out", edit.relay.input_cards[0].id);
    let target = format!(
        "{}:{}",
        edit.relay.steps[0].id, edit.relay.steps[0].inputs[0].id
    );
    let fail = format!("{}:fail", edit.relay.gates[0].id);
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateWire {
                id: String::new(),
                from: input,
                to: target.clone(),
                join_if_occupied: false,
            },
            "",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateWire {
                id: String::new(),
                from: fail,
                to: target.clone(),
                join_if_occupied: true,
            },
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.steps[0].inputs.len(), 1);
    assert!(edit.relay.wires.iter().all(|wire| wire.to == target));
}

#[test]
fn repeated_brief_gate_and_lead_edits_save_nothing() {
    use ahjo_relay_model::GateUpdate;
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let mut edit = store.create_relay("work", "Work", "").unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateStep {
                formation: ahjo_relay_model::Formation::Orchestrated,
                title: "Team".into(),
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateGate {
                title: "Review".into(),
                kinds: vec![ahjo_relay_model::GateKind::Code],
                criterion: "check".into(),
                check: "output_contains".into(),
                check_version: "1".into(),
                check_value: "OK".into(),
                files: vec![],
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    let step = edit.relay.steps[0].id.clone();
    let seat = edit.relay.steps[0].seats[1].id.clone();
    let gate = edit.relay.gates[0].id.clone();
    let patches = [
        RelayChange::SetBrief {
            step_id: step.clone(),
            goal: "Do it".into(),
            repository: String::new(),
            issue: "archon-demo".into(),
            files: vec![],
            links: vec![],
        },
        RelayChange::MakeLead {
            step_id: step,
            seat_id: seat,
        },
        RelayChange::UpdateGate(GateUpdate {
            id: gate,
            criterion: Some("approved".into()),
            ..Default::default()
        }),
    ];
    for patch in patches {
        edit = store.patch("work", pre(&edit), patch.clone(), "").unwrap();
        let unchanged = store.patch("work", pre(&edit), patch, "").unwrap();
        assert_eq!(
            (unchanged.relay.rev, &unchanged.etag),
            (edit.relay.rev, &edit.etag)
        );
    }
}

#[test]
fn comments_refuse_missing_targets_large_replies_and_old_relay_ids() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let original = store.create_relay("work", "First", "").unwrap();
    let patch = |target: &str, text: String| CommentPatch::Add {
        kind: ahjo_relay_model::CommentKind::Change,
        on: target.into(),
        by: "user".into(),
        text,
    };
    assert_eq!(
        store
            .patch_comments("work", "*", patch("missing", "x".into()))
            .unwrap_err()
            .code
            .as_str(),
        "not_found"
    );
    assert_eq!(
        store
            .patch_comments("work", "*", patch("relay", "x".repeat(64 * 1024 + 1)))
            .unwrap_err()
            .code
            .as_str(),
        "comment_too_large"
    );
    let old_comments = store
        .patch_comments("work", "*", patch("relay", "Old".into()))
        .unwrap()
        .edit;
    store.delete_relay("work", pre(&original)).unwrap();
    store.create_relay("work", "Second", "").unwrap();
    assert!(
        store
            .comments_edit("work")
            .unwrap()
            .comments
            .comments
            .is_empty()
    );
    assert_eq!(
        store
            .patch_comments("work", &old_comments.etag, patch("relay", "Stale".into()))
            .unwrap_err()
            .code
            .as_str(),
        "conflict"
    );
    let new_comments = store
        .patch_comments("work", "*", patch("relay", "New".into()))
        .unwrap()
        .edit;
    assert_eq!(new_comments.comments.comments[0].replies[0].text, "New");
    assert_ne!(
        new_comments.comments.relay_id,
        old_comments.comments.relay_id
    );
}

#[test]
fn restore_port_refusals_preserve_revision_and_etag() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("work", "Work", "").unwrap();
    let edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::CreateStep {
                formation: ahjo_relay_model::Formation::Solo,
                title: "Work".into(),
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    let step = &edit.relay.steps[0];
    let repeated = RelayChange::RestorePort {
        step_id: step.id.clone(),
        direction: "input".into(),
        port: step.inputs[0].clone(),
        index: Some(0),
        wires: vec![],
    };
    assert_eq!(
        store
            .patch("work", pre(&edit), repeated, "")
            .unwrap_err()
            .code
            .as_str(),
        "invalid_card_restore"
    );
    let invalid = RelayChange::RestorePort {
        step_id: step.id.clone(),
        direction: "in".into(),
        port: step.inputs[0].clone(),
        index: Some(0),
        wires: vec![],
    };
    assert_eq!(
        store
            .patch("work", pre(&edit), invalid, "")
            .unwrap_err()
            .code
            .as_str(),
        "invalid_port_direction"
    );
    assert_eq!(store.relay_edit("work").unwrap().etag, edit.etag);
}

#[test]
fn step_title_and_brief_commit_atomically() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let created = store.create_relay("work", "Work", "user").unwrap();
    let created = store
        .patch(
            "work",
            pre(&created),
            RelayChange::CreateStep {
                formation: ahjo_relay_model::Formation::Solo,
                title: "Old".into(),
                x: 0,
                y: 0,
            },
            "user",
        )
        .unwrap();
    let id = created.relay.steps[0].id.clone();
    let bad = ahjo_relay_model::Brief {
        goal: "Goal".into(),
        files: vec!["relative".into()],
        ..Default::default()
    };
    assert!(
        store
            .patch(
                "work",
                pre(&created),
                RelayChange::EditStep {
                    id: id.clone(),
                    title: "New".into(),
                    brief: Some(bad)
                },
                "user"
            )
            .is_err()
    );
    assert_eq!(store.relay_edit("work").unwrap().etag, created.etag);
    let brief = ahjo_relay_model::Brief {
        goal: "Goal".into(),
        ..Default::default()
    };
    let changed = store
        .patch(
            "work",
            pre(&created),
            RelayChange::EditStep {
                id,
                title: "New".into(),
                brief: Some(brief.clone()),
            },
            "user",
        )
        .unwrap();
    assert_eq!(changed.relay.rev, created.relay.rev + 1);
    assert_eq!(changed.relay.steps[0].title, "New");
    assert_eq!(changed.relay.steps[0].brief, Some(brief));
}

#[test]
fn swapping_staffing_is_one_revision_and_reversible_across_steps() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let mut edit = store.create_relay("work", "Work", "").unwrap();
    for title in ["First", "Second"] {
        edit = store
            .patch(
                "work",
                pre(&edit),
                RelayChange::CreateStep {
                    formation: ahjo_relay_model::Formation::Solo,
                    title: title.into(),
                    x: 0,
                    y: 0,
                },
                "",
            )
            .unwrap();
    }
    let a = &edit.relay.steps[0];
    let b = &edit.relay.steps[1];
    let (af, aseat, bf, bseat) = (
        a.id.clone(),
        a.seats[0].id.clone(),
        b.id.clone(),
        b.seats[0].id.clone(),
    );
    edit = store
        .patch(
            "work",
            pre(&edit),
            RelayChange::StaffSeat {
                step_id: af.clone(),
                seat_id: aseat.clone(),
                agent: "builder".into(),
                harness: ahjo_relay_model::Harness::ClaudeCode,
                model: "opus".into(),
                effort: ahjo_relay_model::Effort::Medium,
            },
            "",
        )
        .unwrap();
    let swap = || RelayChange::SwapSeats {
        from_step: af.clone(),
        from_seat: aseat.clone(),
        to_step: bf.clone(),
        to_seat: bseat.clone(),
    };
    let before = edit.relay.rev;
    edit = store.patch("work", pre(&edit), swap(), "").unwrap();
    assert_eq!(edit.relay.rev, before + 1);
    assert_eq!(edit.relay.steps[0].seats[0].agent, "");
    assert_eq!(edit.relay.steps[1].seats[0].agent, "builder");
    edit = store.patch("work", pre(&edit), swap(), "").unwrap();
    assert_eq!(edit.relay.steps[0].seats[0].agent, "builder");
    assert_eq!(edit.relay.steps[1].seats[0].agent, "");
    let invalid = RelayChange::SwapSeats {
        from_step: af,
        from_seat: aseat,
        to_step: bf,
        to_seat: "missing".into(),
    };
    assert_eq!(
        store
            .patch("work", pre(&edit), invalid, "")
            .unwrap_err()
            .code
            .as_str(),
        "not_found"
    );
    assert_eq!(
        store.read_relay("work").unwrap().steps[0].seats[0].agent,
        "builder"
    );
}

#[test]
fn deleted_relay_archives_can_be_listed_and_removed_without_touching_reused_slug() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let original = store.create_relay("work", "Original", "user").unwrap();
    let original = store
        .patch(
            "work",
            pre(&original),
            RelayChange::CreateEnd {
                title: "Done".into(),
                outcome: ahjo_relay_model::EndOutcome::Done,
                x: 10,
                y: 20,
            },
            "user",
        )
        .unwrap();
    store
        .patch_comments(
            "work",
            "*",
            CommentPatch::Add {
                kind: ahjo_relay_model::CommentKind::Change,
                on: "relay".into(),
                by: "user".into(),
                text: "original comments".into(),
            },
        )
        .unwrap();
    std::fs::create_dir_all(dir.0.join("runs")).unwrap();
    std::fs::write(dir.0.join("runs/run_1.ndjson"), "retained history").unwrap();
    let deleted = store.delete_relay("work", pre(&original)).unwrap();
    let current = store.create_relay("work", "Replacement", "user").unwrap();
    store
        .patch_comments(
            "work",
            "*",
            CommentPatch::Add {
                kind: ahjo_relay_model::CommentKind::Change,
                on: "relay".into(),
                by: "user".into(),
                text: "replacement comments".into(),
            },
        )
        .unwrap();
    let archives = store.relay_archives().unwrap();
    assert_eq!(archives.len(), 1);
    assert_eq!(
        (&archives[0].slug, &archives[0].archive_id),
        (&deleted.slug, &deleted.archive_id)
    );
    assert!(
        archives[0].relay
            && archives[0].layout
            && archives[0].comments
            && !archives[0].retained_comments
    );
    assert_eq!(
        store
            .remove_relay_archive("work", &deleted.archive_id)
            .unwrap(),
        archives[0]
    );
    assert!(store.relay_archives().unwrap().is_empty());
    assert_eq!(store.relay_edit("work").unwrap().relay.id, current.relay.id);
    assert_eq!(
        store.comments_edit("work").unwrap().comments.comments[0].replies[0].text,
        "replacement comments"
    );
    assert_eq!(
        std::fs::read_to_string(dir.0.join("runs/run_1.ndjson")).unwrap(),
        "retained history"
    );
    assert_eq!(
        store
            .remove_relay_archive("work", &deleted.archive_id)
            .unwrap_err()
            .code,
        "not_found"
    );
}

#[test]
fn orphan_and_partial_archives_remain_listable_and_removable() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    std::fs::create_dir_all(dir.0.join("relays")).unwrap();
    std::fs::create_dir_all(dir.0.join("layout")).unwrap();
    let relay = dir.0.join("relays/old.relay.toml.deleted-archive_legacy");
    let layout = dir.0.join("layout/old.layout.toml.deleted-archive_legacy");
    std::fs::write(&relay, "an unreadable archived definition").unwrap();
    std::fs::create_dir(&layout).unwrap(); // Removal must not recursively delete this directory.
    assert!(store.remove_relay_archive("old", "archive_legacy").is_err());
    let list = store.relay_archives().unwrap();
    assert_eq!(list.len(), 1);
    assert!(list[0].relay && list[0].layout);
    std::fs::remove_dir(&layout).unwrap();
    let removed = store.remove_relay_archive("old", "archive_legacy").unwrap();
    assert!(removed.relay && !removed.layout);
    std::fs::write(&layout, "orphan layout").unwrap();
    let orphan = store.relay_archives().unwrap();
    assert_eq!(orphan.len(), 1);
    assert!(!orphan[0].relay && orphan[0].layout);
    assert_eq!(
        store.remove_relay_archive("old", "archive_legacy").unwrap(),
        orphan[0]
    );
    assert!(store.relay_archives().unwrap().is_empty());

    // A failure after the layout was removed leaves the remaining component
    // discoverable and removable on a later retry.
    std::fs::create_dir(&relay).unwrap();
    std::fs::write(&layout, "layout").unwrap();
    assert!(store.remove_relay_archive("old", "archive_legacy").is_err());
    let partial = store.relay_archives().unwrap();
    assert_eq!(partial.len(), 1);
    assert!(partial[0].relay && !partial[0].layout);
    std::fs::remove_dir(&relay).unwrap();
    std::fs::write(&relay, "archive").unwrap();
    assert_eq!(
        store.remove_relay_archive("old", "archive_legacy").unwrap(),
        partial[0]
    );
    assert!(store.relay_archives().unwrap().is_empty());
}

#[test]
fn archive_removal_rejects_traversal_and_malformed_ids() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    for (slug, id) in [
        ("../outside", "archive_a"),
        ("work", "../../outside"),
        ("work", "archive_"),
        ("work/else", "archive_a"),
        ("work", "archive_a/b"),
    ] {
        assert!(
            store.remove_relay_archive(slug, id).is_err(),
            "{slug:?} {id:?}"
        );
    }
}

#[cfg(unix)]
#[test]
fn removing_an_archived_symlink_does_not_touch_its_target() {
    use std::os::unix::fs::symlink;
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    std::fs::create_dir_all(dir.0.join("relays")).unwrap();
    let target = dir.0.join("outside.toml");
    std::fs::write(&target, "precious").unwrap();
    let archived = dir.0.join("relays/link.relay.toml.deleted-archive_link");
    symlink(&target, &archived).unwrap();
    assert_eq!(store.relay_archives().unwrap().len(), 1);
    assert!(
        store
            .remove_relay_archive("link", "archive_link")
            .unwrap()
            .relay
    );
    assert!(!archived.exists());
    assert_eq!(std::fs::read_to_string(target).unwrap(), "precious");
}

#[test]
fn legacy_retained_comments_are_listed_only_for_the_matching_archived_relay() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let original = store.create_relay("work", "Original", "user").unwrap();
    store
        .patch_comments(
            "work",
            "*",
            CommentPatch::Add {
                kind: ahjo_relay_model::CommentKind::Change,
                on: "relay".into(),
                by: "user".into(),
                text: "legacy comment".into(),
            },
        )
        .unwrap();
    let removed = store.delete_relay("work", pre(&original)).unwrap();
    let live_comments = dir.0.join("comments/work.comments.toml");
    std::fs::rename(
        dir.0.join(format!(
            "comments/work.comments.toml.deleted-{}",
            removed.archive_id
        )),
        &live_comments,
    )
    .unwrap();
    let archived = store.relay_archives().unwrap();
    assert_eq!(archived.len(), 1);
    assert!(archived[0].relay && archived[0].retained_comments && !archived[0].comments);
    // A replacement with a different relay ID does not own the old comments.
    let replacement = store.create_relay("work", "Replacement", "user").unwrap();
    assert!(store.relay_archives().unwrap()[0].retained_comments);
    let purged = store
        .remove_relay_archive("work", &removed.archive_id)
        .unwrap();
    assert!(purged.retained_comments);
    assert!(!live_comments.exists());
    assert_eq!(
        store.relay_edit("work").unwrap().relay.id,
        replacement.relay.id
    );
}

#[test]
fn legacy_comments_are_not_claimed_when_ownership_is_ambiguous_or_live() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let original = store.create_relay("work", "Original", "user").unwrap();
    store
        .patch_comments(
            "work",
            "*",
            CommentPatch::Add {
                kind: ahjo_relay_model::CommentKind::Change,
                on: "relay".into(),
                by: "user".into(),
                text: "comments".into(),
            },
        )
        .unwrap();
    let removed = store.delete_relay("work", pre(&original)).unwrap();
    let live_comments = dir.0.join("comments/work.comments.toml");
    std::fs::rename(
        dir.0.join(format!(
            "comments/work.comments.toml.deleted-{}",
            removed.archive_id
        )),
        &live_comments,
    )
    .unwrap();
    let archived = dir.0.join(format!(
        "relays/work.relay.toml.deleted-{}",
        removed.archive_id
    ));
    let second = dir.0.join("relays/work.relay.toml.deleted-archive_second");
    std::fs::copy(&archived, &second).unwrap();
    assert!(
        store
            .relay_archives()
            .unwrap()
            .iter()
            .all(|archive| !archive.retained_comments)
    );
    // A live definition with the same identity also prevents the archive from
    // claiming comments, even when it is the sole archive.
    std::fs::remove_file(second).unwrap();
    std::fs::copy(&archived, dir.0.join("relays/work.relay.toml")).unwrap();
    assert!(!store.relay_archives().unwrap()[0].retained_comments);
    store
        .remove_relay_archive("work", &removed.archive_id)
        .unwrap();
    assert!(live_comments.exists());
    assert_eq!(
        store.comments_edit("work").unwrap().comments.comments[0].replies[0].text,
        "comments"
    );
}

#[test]
fn orphaned_comment_archives_are_listed_and_removed() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    std::fs::create_dir_all(dir.0.join("comments")).unwrap();
    let comments = dir
        .0
        .join("comments/work.comments.toml.deleted-archive_comments");
    std::fs::write(&comments, "old comment archive").unwrap();
    let archives = store.relay_archives().unwrap();
    assert_eq!(archives.len(), 1);
    assert!(archives[0].comments && !archives[0].relay && !archives[0].layout);
    assert_eq!(
        store
            .remove_relay_archive("work", "archive_comments")
            .unwrap(),
        archives[0]
    );
    assert!(!comments.exists());
}

#[test]
fn deleting_refuses_unreadable_notes_without_archiving_the_relay() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let original = store.create_relay("work", "Original", "user").unwrap();
    std::fs::create_dir_all(dir.0.join("comments")).unwrap();
    let path = dir.0.join("comments/work.comments.toml");
    std::fs::write(&path, "not a valid comment file").unwrap();
    let error = store.delete_relay("work", pre(&original)).unwrap_err();
    assert_eq!(error.code, "invalid_definition_source");
    assert_eq!(
        store.relay_edit("work").unwrap().relay.id,
        original.relay.id
    );
    assert_eq!(
        std::fs::read_to_string(path).unwrap(),
        "not a valid comment file"
    );
    assert!(store.relay_archives().unwrap().is_empty());
}

#[test]
fn deleting_a_replacement_does_not_archive_or_remove_older_unrelated_comments() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let old = store.create_relay("work", "Old", "user").unwrap();
    store
        .patch_comments(
            "work",
            "*",
            CommentPatch::Add {
                kind: ahjo_relay_model::CommentKind::Change,
                on: "relay".into(),
                by: "user".into(),
                text: "older comments".into(),
            },
        )
        .unwrap();
    let old_archive = store.delete_relay("work", pre(&old)).unwrap();
    let live_comments = dir.0.join("comments/work.comments.toml");
    std::fs::rename(
        dir.0.join(format!(
            "comments/work.comments.toml.deleted-{}",
            old_archive.archive_id
        )),
        &live_comments,
    )
    .unwrap();
    let replacement = store.create_relay("work", "Replacement", "user").unwrap();
    let replacement_archive = store.delete_relay("work", pre(&replacement)).unwrap();
    assert!(live_comments.exists());
    let archives = store.relay_archives().unwrap();
    let original = archives
        .iter()
        .find(|item| item.archive_id == old_archive.archive_id)
        .unwrap();
    let newer = archives
        .iter()
        .find(|item| item.archive_id == replacement_archive.archive_id)
        .unwrap();
    assert!(original.retained_comments);
    assert!(!newer.comments && !newer.retained_comments);
    store
        .remove_relay_archive("work", &replacement_archive.archive_id)
        .unwrap();
    assert!(live_comments.exists());
    assert!(
        store
            .remove_relay_archive("work", &old_archive.archive_id)
            .unwrap()
            .retained_comments
    );
    assert!(!live_comments.exists());
}

#[test]
fn staffing_resolves_agent_defaults_and_validates_effective_overrides() {
    use ahjo_relay_model::{Effort, HARNESS_DEFAULT_MODEL, Harness};
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let mut setup = store.saved_agents().agent_edit("builder").unwrap();
    setup.agent.harness = Harness::OpenAiCodex;
    setup.agent.model = "test-model".into();
    setup.agent.effort = Effort::Ultra;
    store
        .saved_agents()
        .edit("builder", &setup.etag, setup.agent)
        .unwrap();
    let relay = store.create_relay("inherit", "Inherit", "").unwrap();
    let relay = store
        .patch(
            "inherit",
            pre(&relay),
            RelayChange::CreateStep {
                formation: ahjo_relay_model::Formation::Solo,
                title: "Work".into(),
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    let step_id = relay.relay.steps[0].id.clone();
    let seat_id = relay.relay.steps[0].seats[0].id.clone();
    let change = |harness, model: &str, effort| RelayChange::StaffSeat {
        step_id: step_id.clone(),
        seat_id: seat_id.clone(),
        agent: "builder".into(),
        harness,
        model: model.into(),
        effort,
    };
    let relay = store
        .patch(
            "inherit",
            pre(&relay),
            change(Harness::Unset, "", Effort::Unset),
            "",
        )
        .unwrap();
    let seat = &relay.relay.steps[0].seats[0];
    assert_eq!(seat.agent, "builder");
    assert_eq!(seat.harness, Harness::Unset);
    assert_eq!(seat.effort, Effort::Unset);
    assert!(seat.model.is_empty());
    let before = relay.etag.clone();
    let error = store
        .patch(
            "inherit",
            pre(&relay),
            change(Harness::ClaudeCode, "", Effort::Unset),
            "",
        )
        .unwrap_err();
    assert_eq!(error.code, "invalid_seat_settings");
    assert_eq!(store.relay_edit("inherit").unwrap().etag, before);
    let relay = store
        .patch(
            "inherit",
            pre(&relay),
            change(Harness::OpenAiCodex, HARNESS_DEFAULT_MODEL, Effort::High),
            "",
        )
        .unwrap();
    assert_eq!(relay.relay.steps[0].seats[0].model, HARNESS_DEFAULT_MODEL);
}
