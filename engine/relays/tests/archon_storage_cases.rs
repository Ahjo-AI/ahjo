use ahjo_relay_engine::Store;
use ahjo_relay_model::{Precondition, RelayChange};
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

// Ported from Archon's store_test.go: creation must not clobber a definition.
#[test]
fn create_relay_defaults_title_and_refuses_duplicate_without_clobber() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("poems", "", "agent:test").unwrap();
    assert_eq!(edit.relay.title, "poems");
    assert_eq!(edit.relay.rev, 1);
    assert!(edit.relay.id.starts_with("rel_"));
    let path = dir.0.join("relays/poems.relay.toml");
    let before = std::fs::read(&path).unwrap();
    assert_eq!(
        store
            .create_relay("poems", "Different", "")
            .unwrap_err()
            .code
            .as_str(),
        "already_exists"
    );
    assert_eq!(std::fs::read(path).unwrap(), before);
    assert!(store.create_relay("bad/path", "", "").is_err());
}

// Ported from store_test.go: wildcard can recreate only the missing layout.
#[test]
fn missing_layout_can_be_recreated_without_dirtying_the_relay() {
    use ahjo_relay_model::{LayoutCard, LayoutPatch};
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("layout", "Layout", "").unwrap();
    let path = dir.0.join("relays/layout.relay.toml");
    let before = std::fs::read(&path).unwrap();
    let nodes = vec![LayoutCard {
        id: "fmn_example".into(),
        x: 7,
        y: -9,
    }];
    assert_eq!(
        store
            .patch_layout("layout", "old", LayoutPatch::Cards(nodes.clone()))
            .unwrap_err()
            .code
            .as_str(),
        "not_found"
    );
    assert_eq!(
        store
            .patch_layout("layout", "*", LayoutPatch::Wires(vec![]))
            .unwrap_err()
            .code
            .as_str(),
        "not_found"
    );
    let saved = store
        .patch_layout("layout", "*", LayoutPatch::Cards(nodes.clone()))
        .unwrap();
    assert_eq!(saved.layout.cards, nodes);
    assert_eq!(saved.layout.relay_rev, edit.relay.rev);
    assert_eq!(std::fs::read(path).unwrap(), before);
    assert_eq!(
        store
            .patch_layout("layout", "*", LayoutPatch::Cards(nodes))
            .unwrap_err()
            .code
            .as_str(),
        "conflict"
    );
}

// Ported from toml_value_fidelity_test.go: valid TOML strings must be decoded,
// and changing one field must retain unrelated multiline values and comments.
#[test]
fn editing_decoded_multiline_toml_keeps_unrelated_values() {
    let dir = Scratch::new();
    std::fs::create_dir_all(dir.0.join("relays")).unwrap();
    let path = dir.0.join("relays/quoted.relay.toml");
    let raw = r###"schema = 7
id = 'msn_quoted'
slug = 'quoted'
"ti\u0074le" = """
Old title
continued
""" # keep title comment
rev = 1

[[input_card]]
id = 'inp_main'
title = 'Frame #1'
goal = """
Line one
Line \u0023 two
""" # preserve goal
"###;
    std::fs::write(&path, raw).unwrap();
    let store = Store::new(&dir.0);
    let edit = store.relay_edit("quoted").unwrap();
    assert_eq!(edit.relay.input_cards[0].goal, "Line one\nLine # two\n");
    let updated = store
        .patch(
            "quoted",
            pre(&edit),
            RelayChange::Title("New title".into()),
            "",
        )
        .unwrap();
    assert_eq!(updated.relay.title, "New title");
    let after = std::fs::read_to_string(&path).unwrap();
    assert!(!after.contains("Old title"));
    assert!(after.contains("# keep title comment"));
    assert!(after.contains("Line \\u0023 two"));
    assert!(after.contains("# preserve goal"));
}

// Archon's unknown-field preservation cases are represented as strict-source
// refusal: Ahjo's established schema deliberately rejects unknown fields.
#[test]
fn invalid_definition_source_is_never_changed_by_an_edit() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("invalid", "Invalid", "").unwrap();
    let path = dir.0.join("relays/invalid.relay.toml");
    let raw = format!(
        "{}futureRoot = '''\nunknown # text\n'''\n",
        std::fs::read_to_string(&path).unwrap()
    );
    std::fs::write(&path, &raw).unwrap();
    assert!(
        store
            .patch(
                "invalid",
                pre(&edit),
                RelayChange::Title("Changed".into()),
                ""
            )
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), raw);
}

#[cfg(unix)]
#[test]
fn writes_follow_a_symlinked_definition_directory() {
    use std::os::unix::fs::symlink;
    let dir = Scratch::new();
    let target = dir.0.join("actual-relays");
    std::fs::create_dir_all(&target).unwrap();
    symlink("actual-relays", dir.0.join("relays")).unwrap();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("linked", "Linked", "").unwrap();
    let edit = store
        .patch(
            "linked",
            pre(&edit),
            RelayChange::Title("Updated".into()),
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.title, "Updated");
    assert!(
        std::fs::symlink_metadata(dir.0.join("relays"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert!(
        std::fs::read_to_string(target.join("linked.relay.toml"))
            .unwrap()
            .contains("Updated")
    );
}

// Ported from notes_test.go: competing editors cannot overwrite comments.
#[test]
fn comments_append_in_order_and_stale_writers_do_not_clobber() {
    use ahjo_relay_model::{CommentKind, CommentPatch};
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let relay = store.create_relay("remarks", "Remarks", "").unwrap();
    let relay_path = dir.0.join("relays/remarks.relay.toml");
    let relay_before = std::fs::read(&relay_path).unwrap();
    let add = |by: &str, text: &str| CommentPatch::Add {
        kind: CommentKind::Change,
        on: "relay".into(),
        by: by.into(),
        text: text.into(),
    };
    let one = store
        .patch_comments("remarks", "*", add("user", "First"))
        .unwrap()
        .edit;
    let two = store
        .patch_comments("remarks", &one.etag, add("agent:two", "Second"))
        .unwrap()
        .edit;
    let path = dir.0.join("comments/remarks.comments.toml");
    let before = std::fs::read(&path).unwrap();
    assert_eq!(
        store
            .patch_comments("remarks", &one.etag, add("user", "Stale"))
            .unwrap_err()
            .code
            .as_str(),
        "conflict"
    );
    assert_eq!(std::fs::read(path).unwrap(), before);
    assert_eq!(
        (two.comments.comments.iter())
            .map(|c| c.replies[0].text.as_str())
            .collect::<Vec<_>>(),
        ["First", "Second"]
    );
    assert_eq!(std::fs::read(relay_path).unwrap(), relay_before);
    assert_eq!(store.relay_edit("remarks").unwrap().etag, relay.etag);
}

// Ported from toml_value_fidelity_test.go: paired creates and deletes must
// reject a malformed layout before either document is published.
#[test]
fn invalid_layout_blocks_every_paired_node_create_and_delete() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let mut edit = store.create_relay("paired", "Paired", "").unwrap();
    edit = store
        .patch(
            "paired",
            pre(&edit),
            RelayChange::CreateInputCard {
                title: "Input".into(),
                goal: "".into(),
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
            "paired",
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
            "paired",
            pre(&edit),
            RelayChange::CreateGate {
                title: "Review".into(),
                kinds: vec![ahjo_relay_model::GateKind::Judge],
                criterion: "".into(),
                check: "".into(),
                check_version: "".into(),
                check_value: "".into(),
                files: vec![],
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    let path = dir.0.join("relays/paired.relay.toml");
    let layout_path = dir.0.join("layout/paired.layout.toml");
    let relay_before = std::fs::read(&path).unwrap();
    let invalid = format!(
        "schema = 4\nrelay_id = {:?}\n\"relay\\u005fid\" = 'duplicate'\nrelay_rev = 1\n",
        edit.relay.id
    );
    std::fs::write(&layout_path, &invalid).unwrap();
    let cases = vec![
        RelayChange::CreateInputCard {
            title: "New".into(),
            goal: "".into(),
            files: vec![],
            user_channel: ahjo_relay_model::UserChannel::Unset,
            x: 0,
            y: 0,
        },
        RelayChange::CreateStep {
            formation: ahjo_relay_model::Formation::Solo,
            title: "New".into(),
            x: 0,
            y: 0,
        },
        RelayChange::CreateGate {
            title: "New".into(),
            kinds: vec![ahjo_relay_model::GateKind::Judge],
            criterion: "".into(),
            check: "".into(),
            check_version: "".into(),
            check_value: "".into(),
            files: vec![],
            x: 0,
            y: 0,
        },
        RelayChange::DeleteInputCard {
            id: edit.relay.input_cards[0].id.clone(),
        },
        RelayChange::DeleteStep {
            id: edit.relay.steps[0].id.clone(),
        },
        RelayChange::DeleteGate {
            id: edit.relay.gates[0].id.clone(),
        },
    ];
    for patch in cases {
        assert!(store.patch("paired", pre(&edit), patch, "").is_err());
        assert_eq!(std::fs::read(&path).unwrap(), relay_before);
        assert_eq!(std::fs::read_to_string(&layout_path).unwrap(), invalid);
    }
}

// Port of TestBoardNoteThreadsAppendAndLimitEditsToTheAuthor.
#[test]
fn replies_can_be_changed_or_removed_only_by_their_author() {
    use ahjo_relay_model::{CommentKind, CommentPatch};
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("remarks", "Remarks", "").unwrap();
    let edit = store
        .patch(
            "remarks",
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
    let target = edit.relay.steps[0].id.clone();
    let first = store
        .patch_comments(
            "remarks",
            "*",
            CommentPatch::Add {
                kind: CommentKind::Change,
                on: target.clone(),
                by: "user".into(),
                text: "Map first".into(),
            },
        )
        .unwrap()
        .edit;
    let comment = first.comments.comments[0].id.clone();
    let users = first.comments.comments[0].replies[0].id.clone();
    let second = store
        .patch_comments(
            "remarks",
            &first.etag,
            CommentPatch::Reply {
                comment_id: comment.clone(),
                by: "agent:worker".into(),
                text: "Agreed".into(),
                resolves: false,
            },
        )
        .unwrap()
        .edit;
    let agent = second.comments.comments[0].replies[1].id.clone();
    assert_ne!(users, agent);
    let unauthorized = CommentPatch::Edit {
        comment_id: comment.clone(),
        by: "agent:worker".into(),
        reply_id: users.clone(),
        text: "Overwrite".into(),
    };
    assert_eq!(
        store
            .patch_comments("remarks", &second.etag, unauthorized)
            .unwrap_err()
            .code
            .as_str(),
        "comment_author_mismatch"
    );
    let updated = store
        .patch_comments(
            "remarks",
            &second.etag,
            CommentPatch::Edit {
                comment_id: comment.clone(),
                by: "agent:worker".into(),
                reply_id: agent.clone(),
                text: "Agreed; add a planner".into(),
            },
        )
        .unwrap()
        .edit;
    let replies = &updated.comments.comments[0].replies;
    assert_eq!(replies[0].text, "Map first");
    assert_eq!(replies[1].id, agent);
    assert_eq!(replies[1].text, "Agreed; add a planner");
    assert!(replies[1].edited_at.is_some());
    let deleted = store
        .patch_comments(
            "remarks",
            &updated.etag,
            CommentPatch::Delete {
                comment_id: comment.clone(),
                by: "agent:worker".into(),
                reply_id: agent,
            },
        )
        .unwrap()
        .edit;
    assert_eq!(deleted.comments.comments[0].replies.len(), 1);
    // The last reply gone, the comment goes with it.
    let cleared = store
        .patch_comments(
            "remarks",
            &deleted.etag,
            CommentPatch::Delete {
                comment_id: comment,
                by: "user".into(),
                reply_id: users,
            },
        )
        .unwrap()
        .edit;
    assert!(cleared.comments.comments.is_empty());
}

#[test]
fn partial_layout_patches_keep_other_nodes_and_edges() {
    use ahjo_relay_model::{LayoutCard, LayoutPatch, LayoutWire};
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    store.create_relay("canvas", "Canvas", "").unwrap();
    let node = |id: &str, x, y| LayoutCard {
        id: id.into(),
        x,
        y,
    };
    let edge = |id: &str, lane: &str| LayoutWire {
        id: id.into(),
        lane: lane.into(),
    };
    let layout = store
        .patch_layout(
            "canvas",
            "*",
            LayoutPatch::Cards(vec![node("a", 1, 2), node("b", 3, 4)]),
        )
        .unwrap();
    let layout = store
        .patch_layout(
            "canvas",
            &layout.etag,
            LayoutPatch::Wires(vec![edge("e1", "top"), edge("e2", "bottom")]),
        )
        .unwrap();
    let layout = store
        .patch_layout(
            "canvas",
            &layout.etag,
            LayoutPatch::Cards(vec![node("a", 20, 30), node("c", 5, 6)]),
        )
        .unwrap();
    assert_eq!(
        layout.layout.cards,
        vec![node("a", 20, 30), node("b", 3, 4), node("c", 5, 6)]
    );
    assert_eq!(
        layout.layout.wires,
        vec![edge("e1", "top"), edge("e2", "bottom")]
    );
    let layout = store
        .patch_layout(
            "canvas",
            &layout.etag,
            LayoutPatch::Wires(vec![edge("e1", "middle"), edge("e3", "new")]),
        )
        .unwrap();
    assert_eq!(
        layout.layout.wires,
        vec![
            edge("e1", "middle"),
            edge("e2", "bottom"),
            edge("e3", "new")
        ]
    );
    assert_eq!(layout.layout.cards[1], node("b", 3, 4));
}

#[test]
fn empty_and_populated_inline_node_arrays_are_editable() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    store.create_relay("inline", "Inline", "").unwrap();
    let path = dir.0.join("relays/inline.relay.toml");
    let raw = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{raw}step = []\ngate = [{{ id = 'gate_existing', title = 'Review', kinds = ['judge'] }}]\nwire = []\n")).unwrap();
    let edit = store.relay_edit("inline").unwrap();
    let edit = store
        .patch(
            "inline",
            pre(&edit),
            RelayChange::CreateStep {
                formation: ahjo_relay_model::Formation::Solo,
                title: "Worker".into(),
                x: 4,
                y: 5,
            },
            "",
        )
        .unwrap();
    let step = edit.relay.steps[0].id.clone();
    let edit = store
        .patch(
            "inline",
            pre(&edit),
            RelayChange::UpdateStep {
                id: step.clone(),
                title: Some("Renamed".into()),
                node: None,
            },
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.steps[0].title, "Renamed");
    let edit = store
        .patch(
            "inline",
            pre(&edit),
            RelayChange::UpdateGate(ahjo_relay_model::GateUpdate {
                id: "gate_existing".into(),
                criterion: Some("Approved".into()),
                ..Default::default()
            }),
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.gates[0].criterion, "Approved");
    let edit = store
        .patch(
            "inline",
            pre(&edit),
            RelayChange::DeleteStep { id: step },
            "",
        )
        .unwrap();
    assert!(edit.relay.steps.is_empty());
    let edit = store
        .patch(
            "inline",
            pre(&edit),
            RelayChange::DeleteGate {
                id: "gate_existing".into(),
            },
            "",
        )
        .unwrap();
    assert!(edit.relay.gates.is_empty());
}

#[test]
fn populated_inline_steps_and_wires_can_be_updated_and_deleted() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    store.create_relay("inline", "Inline", "").unwrap();
    let path = dir.0.join("relays/inline.relay.toml");
    let raw = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, format!("{raw}step = [{{ id = 'fmn_a', formation = 'solo', title = 'A', seat = [{{ id = 'seat_a', label = 'Worker' }}], output = [{{ id = 'port_out', label = 'Out' }}] }}, {{ id = 'fmn_b', formation = 'solo', title = 'B', seat = [{{ id = 'seat_b', label = 'Worker' }}], input = [{{ id = 'port_in', label = 'In' }}] }}]\nwire = [{{ id = 'edge_a', from = 'fmn_a:port_out', to = 'fmn_b:port_in' }}]\n")).unwrap();
    let edit = store.relay_edit("inline").unwrap();
    let edit = store
        .patch(
            "inline",
            pre(&edit),
            RelayChange::UpdateStep {
                id: "fmn_a".into(),
                title: Some("Updated".into()),
                node: None,
            },
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.steps[0].title, "Updated");
    // A step is placed on a node and back on the coordinator (#124).
    let set_node = |edit: &ahjo_relay_model::Edit, node: &str| {
        store
            .patch(
                "inline",
                pre(edit),
                RelayChange::UpdateStep {
                    id: "fmn_a".into(),
                    title: None,
                    node: Some(node.into()),
                },
                "",
            )
            .unwrap()
    };
    let edit = set_node(&edit, " landmass/windows ");
    assert_eq!(edit.relay.steps[0].node, "landmass/windows");
    let edit = set_node(&edit, "");
    assert_eq!(edit.relay.steps[0].node, "");
    assert!(!std::fs::read_to_string(&path).unwrap().contains("\nnode"));
    let edit = store
        .patch(
            "inline",
            pre(&edit),
            RelayChange::DeleteStep { id: "fmn_a".into() },
            "",
        )
        .unwrap();
    assert_eq!(edit.relay.steps.len(), 1);
    assert!(edit.relay.wires.is_empty());
}

#[test]
fn inline_note_entries_become_comments_that_can_be_edited_and_deleted() {
    use ahjo_relay_model::{CommentKind, CommentPatch};
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let relay = store
        .create_relay("inline-comments", "Comments", "")
        .unwrap();
    let comments_dir = dir.0.join("comments");
    std::fs::create_dir_all(&comments_dir).unwrap();
    // Written as the relay was made, the first is what it is for.
    let at = &relay.relay.updated_at;
    std::fs::write(comments_dir.join("inline-comments.comments.toml"), format!("schema = 4\nrelay_id = {:?}\nrev = 1\nupdated_at = '{at}'\nentry = [{{ id = 'nte_a', target = 'relay', author = 'human:ui', created_at = '{at}', text = 'Before' }}, {{ id = 'nte_b', target = 'relay', author = 'human:ui', created_at = '{at}', text = 'Later' }}]\n", relay.relay.id)).unwrap();
    let comments = store.comments_edit("inline-comments").unwrap();
    let kinds: Vec<_> = (comments.comments.comments.iter())
        .map(|c| (c.id.as_str(), c.kind))
        .collect();
    assert_eq!(
        kinds,
        [
            ("cmt_a", CommentKind::Annotation),
            ("cmt_b", CommentKind::Change)
        ]
    );
    let comments = store
        .patch_comments(
            "inline-comments",
            &comments.etag,
            CommentPatch::Edit {
                comment_id: "cmt_a".into(),
                by: "user".into(),
                reply_id: "nte_a".into(),
                text: "After".into(),
            },
        )
        .unwrap()
        .edit;
    assert_eq!(comments.comments.comments[0].replies[0].text, "After");
    let comments = store
        .patch_comments(
            "inline-comments",
            &comments.etag,
            CommentPatch::Delete {
                comment_id: "cmt_a".into(),
                by: "user".into(),
                reply_id: "nte_a".into(),
            },
        )
        .unwrap()
        .edit;
    assert_eq!(comments.comments.comments.len(), 1);
}

#[test]
fn inline_layout_nodes_and_edges_accept_partial_updates() {
    use ahjo_relay_model::{LayoutCard, LayoutPatch, LayoutWire};
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let relay = store.create_relay("inline-layout", "Layout", "").unwrap();
    let layout_dir = dir.0.join("layout");
    std::fs::create_dir_all(&layout_dir).unwrap();
    std::fs::write(layout_dir.join("inline-layout.layout.toml"), format!("schema = 4\nrelay_id = {:?}\nrelay_rev = 1\ncard = [{{ id = 'a', x = 1, y = 2 }}, {{ id = 'b', x = 3, y = 4 }}]\nedge = [{{ id = 'e1', lane = 'top' }}, {{ id = 'e2', lane = 'bottom' }}]\n", relay.relay.id)).unwrap();
    let layout = store.layout_edit("inline-layout").unwrap();
    let layout = store
        .patch_layout(
            "inline-layout",
            &layout.etag,
            LayoutPatch::Cards(vec![LayoutCard {
                id: "a".into(),
                x: 20,
                y: 30,
            }]),
        )
        .unwrap();
    assert_eq!(layout.layout.cards[1].x, 3);
    let layout = store
        .patch_layout(
            "inline-layout",
            &layout.etag,
            LayoutPatch::Wires(vec![LayoutWire {
                id: "e1".into(),
                lane: "middle".into(),
            }]),
        )
        .unwrap();
    assert_eq!(layout.layout.wires[1].lane, "bottom");
    assert_eq!(layout.layout.cards[0].x, 20);
}
