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

// Ported from node_update_test.go: partial updates retain all other fields.
#[test]
fn input_and_step_titles_and_hint_can_be_set_and_cleared() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let mut edit = store.create_relay("updates", "Updates", "").unwrap();
    edit = store
        .patch(
            "updates",
            pre(&edit),
            RelayChange::CreateInputCard {
                title: "Frame".into(),
                goal: "Original".into(),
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
            "updates",
            pre(&edit),
            RelayChange::CreateStep {
                formation: ahjo_relay_model::Formation::Solo,
                title: "Map".into(),
                x: 1,
                y: 2,
            },
            "",
        )
        .unwrap();
    let input = edit.relay.input_cards[0].id.clone();
    let step = edit.relay.steps[0].id.clone();
    let layout_path = dir.0.join("layout/updates.layout.toml");
    let layout = std::fs::read(&layout_path).unwrap();
    for (title, goal, hint) in [
        (
            "Frame the goal",
            "Draft a framing",
            "Paste the sketch\nand its sources.",
        ),
        ("", "", ""),
    ] {
        edit = store
            .patch(
                "updates",
                pre(&edit),
                RelayChange::UpdateInputCard(ahjo_relay_model::InputCardUpdate {
                    id: input.clone(),
                    title: Some(title.into()),
                    goal: Some(goal.into()),
                    input_hint: Some(hint.into()),
                    ..Default::default()
                }),
                "",
            )
            .unwrap();
        let card = &edit.relay.input_cards[0];
        assert_eq!(
            (&*card.title, &*card.goal, &*card.input_hint),
            (title, goal, hint)
        );
        assert_eq!(card.id, input);
    }
    for title in ["Map territory", "", "Map again"] {
        edit = store
            .patch(
                "updates",
                pre(&edit),
                RelayChange::UpdateStep {
                    id: step.clone(),
                    title: Some(title.into()),
                    node: None,
                },
                "",
            )
            .unwrap();
        assert_eq!(edit.relay.steps[0].title, title);
        assert_eq!(edit.relay.steps[0].id, step);
        assert_eq!(edit.relay.steps[0].seats.len(), 1);
    }
    let noop = store
        .patch(
            "updates",
            pre(&edit),
            RelayChange::UpdateInputCard(ahjo_relay_model::InputCardUpdate {
                id: input,
                input_hint: Some("".into()),
                ..Default::default()
            }),
            "",
        )
        .unwrap();
    assert_eq!(noop.etag, edit.etag);
    assert!(
        !std::fs::read_to_string(dir.0.join("relays/updates.relay.toml"))
            .unwrap()
            .contains("input_hint")
    );
    assert_eq!(std::fs::read(layout_path).unwrap(), layout);
}

// Ported from gate_update_test.go: invalid changes leave the original bytes intact.
#[test]
fn gate_rejects_bad_kinds_and_checks_without_mutation() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("gate", "Gate", "").unwrap();
    let edit = store
        .patch(
            "gate",
            pre(&edit),
            RelayChange::CreateGate {
                title: "Review".into(),
                kinds: vec![ahjo_relay_model::GateKind::Code],
                criterion: "ready".into(),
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
    let id = edit.relay.gates[0].id.clone();
    let path = dir.0.join("relays/gate.relay.toml");
    let before = std::fs::read(&path).unwrap();
    let error = serde_json::from_value::<ahjo_relay_model::GateUpdate>(serde_json::json!({
        "id": id, "kinds": ["user", "robot"]
    }))
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("robot") && error.contains("code") && error.contains("user"),
        "{error}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), before);
    for (update, code) in [
        (
            ahjo_relay_model::GateUpdate {
                id: id.clone(),
                kinds: Some(vec![]),
                ..Default::default()
            },
            "invalid_gate_kind",
        ),
        (
            ahjo_relay_model::GateUpdate {
                id: id.clone(),
                kinds: Some(vec![ahjo_relay_model::GateKind::Judge]),
                check: Some("output_contains".into()),
                ..Default::default()
            },
            "invalid_code_gate_profile",
        ),
        (
            ahjo_relay_model::GateUpdate {
                id: id.clone(),
                check_version: Some("999".into()),
                ..Default::default()
            },
            "invalid_code_gate_profile",
        ),
        (
            ahjo_relay_model::GateUpdate {
                id: "missing".into(),
                title: Some("x".into()),
                ..Default::default()
            },
            "not_found",
        ),
    ] {
        assert_eq!(
            store
                .patch("gate", pre(&edit), RelayChange::UpdateGate(update), "")
                .unwrap_err()
                .code
                .as_str(),
            code
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
    let changed = store
        .patch(
            "gate",
            pre(&edit),
            RelayChange::UpdateGate(ahjo_relay_model::GateUpdate {
                id,
                title: Some("".into()),
                criterion: Some("".into()),
                check: Some("".into()),
                check_version: Some("".into()),
                check_value: Some("".into()),
                ..Default::default()
            }),
            "",
        )
        .unwrap();
    let gate = &changed.relay.gates[0];
    assert_eq!(
        (
            &*gate.title,
            &*gate.criterion,
            &*gate.check,
            &*gate.check_version,
            &*gate.check_value
        ),
        ("", "", "", "", "")
    );
    let raw = std::fs::read_to_string(path).unwrap();
    assert!(!raw.contains("check_version"));
    assert!(!raw.contains("check_value"));
}

// Ported from seat_settings_test.go: a role is text; the seat states all
// executable settings, and invalid assignments must not touch the file.
#[test]
fn seat_settings_round_trip_and_invalid_assignments_write_nothing() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("seat", "Seat", "").unwrap();
    let mut edit = store
        .patch(
            "seat",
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
    let step = edit.relay.steps[0].id.clone();
    let seat = edit.relay.steps[0].seats[0].id.clone();
    let path = dir.0.join("relays/seat.relay.toml");
    let before = std::fs::read(&path).unwrap();
    for (agent, harness, model, effort) in [
        ("", "claude-code", "opus", ""),
        ("", "", "", "low"),
        ("", "claude-code", "", "ultra"),
        ("", "hermes", "", "low"),
        ("", "claude-code", "opus 5", "low"),
    ] {
        if harness == "hermes" {
            let error = serde_json::from_value::<RelayChange>(serde_json::json!({
                "staff_seat": {"step_id": step, "seat_id": seat, "agent": agent,
                                "harness": harness, "model": model, "effort": effort}
            }))
            .unwrap_err()
            .to_string();
            assert!(
                error.contains("hermes")
                    && error.contains("claude-code")
                    && error.contains("openai-codex"),
                "{error}"
            );
            assert_eq!(std::fs::read(&path).unwrap(), before);
            continue;
        }
        let patch = RelayChange::StaffSeat {
            step_id: step.clone(),
            seat_id: seat.clone(),
            agent: agent.into(),
            harness: harness.parse().unwrap(),
            model: model.into(),
            effort: effort.parse().unwrap(),
        };
        assert_eq!(
            store
                .patch("seat", pre(&edit), patch, "")
                .unwrap_err()
                .code
                .as_str(),
            "invalid_seat_settings"
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
    for (agent, harness, model, effort) in [
        ("", "claude-code", "opus", "low"),
        ("reviewer", "", "", ""),
        ("reviewer", "openai-codex", "", ""),
        ("scout", "openai-codex", "", "xhigh"),
        ("", "", "", ""),
    ] {
        edit = store
            .patch(
                "seat",
                pre(&edit),
                RelayChange::StaffSeat {
                    step_id: step.clone(),
                    seat_id: seat.clone(),
                    agent: agent.into(),
                    harness: harness.parse().unwrap(),
                    model: model.into(),
                    effort: effort.parse().unwrap(),
                },
                "",
            )
            .unwrap();
        let actual = &store.relay_edit("seat").unwrap().relay.steps[0].seats[0];
        assert_eq!(
            (
                &*actual.agent,
                actual.harness.as_str(),
                &*actual.model,
                actual.effort.as_str()
            ),
            (agent, harness, model, effort)
        );
    }
}

// Ported from no_op_edit_test.go: repeated edits preserve bytes and revision,
// and a stale caller cannot bypass the precondition with a no-op.
#[test]
fn repeated_node_type_port_and_judge_edits_keep_bytes_and_check_etags() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let mut edit = store.create_relay("same", "Same", "").unwrap();
    edit = store
        .patch(
            "same",
            pre(&edit),
            RelayChange::CreateInputCard {
                title: "Input".into(),
                goal: "Goal".into(),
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
            "same",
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
            "same",
            pre(&edit),
            RelayChange::CreateGate {
                title: "Gate".into(),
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
    let f = edit.relay.steps[0].clone();
    let input = edit.relay.input_cards[0].id.clone();
    let gate = edit.relay.gates[0].id.clone();
    let changes = vec![
        RelayChange::UpdateInputCard(ahjo_relay_model::InputCardUpdate {
            id: input,
            title: Some("Framed".into()),
            goal: Some("New goal".into()),
            ..Default::default()
        }),
        RelayChange::UpdateStep {
            id: f.id.clone(),
            title: Some("Renamed".into()),
            node: None,
        },
        RelayChange::SetStepFormation {
            id: f.id.clone(),
            formation: ahjo_relay_model::Formation::Orchestrated,
            keep_seat_id: "".into(),
            seats: None,
        },
        RelayChange::UpdatePort {
            step_id: f.id.clone(),
            port_id: f.inputs[0].id.clone(),
            label: Some("Updated".into()),
            kind: None,
        },
        RelayChange::SetGateJudge {
            gate_id: gate.clone(),
            chain: vec![f.id],
        },
    ];
    let path = dir.0.join("relays/same.relay.toml");
    for patch in changes {
        let stale = pre(&edit);
        edit = store
            .patch("same", stale.clone(), patch.clone(), "")
            .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let repeated = store.patch("same", pre(&edit), patch.clone(), "").unwrap();
        assert_eq!(
            (repeated.relay.rev, repeated.etag),
            (edit.relay.rev, edit.etag.clone())
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(
            store
                .patch("same", stale, patch, "")
                .unwrap_err()
                .code
                .as_str(),
            "conflict"
        );
    }
}

// Port of TestS3StepBriefRejectsUnsafeNonEmptyBeadID. Ahjo's `work`
// takes any written work reference (docs/relays.md).
#[test]
fn brief_rejects_unsafe_issue_references_without_writing() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("brief", "Brief", "").unwrap();
    let edit = store
        .patch(
            "brief",
            pre(&edit),
            RelayChange::CreateStep {
                formation: ahjo_relay_model::Formation::Solo,
                title: "Ship".into(),
                x: 0,
                y: 0,
            },
            "",
        )
        .unwrap();
    let id = edit.relay.steps[0].id.clone();
    let path = dir.0.join("relays/brief.relay.toml");
    let before = std::fs::read(&path).unwrap();
    for work in [
        "nohyphen",
        "Home-123",
        "chlab/123",
        "../home-pfyv",
        "home-pfyv\n",
        "bead:n:relative#home-1",
        "owner/repo#x",
    ] {
        let error = store
            .patch(
                "brief",
                pre(&edit),
                RelayChange::SetBrief {
                    step_id: id.clone(),
                    goal: "Ship".into(),
                    issue: work.into(),
                    repository: String::new(),
                    files: vec![],
                    links: vec![],
                },
                "",
            )
            .unwrap_err();
        assert_eq!(error.code.as_str(), "invalid_issue_ref", "{work:?}");
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }
    let saved = store
        .patch(
            "brief",
            pre(&edit),
            RelayChange::SetBrief {
                step_id: id,
                goal: "Ship".into(),
                repository: String::new(),
                issue: "srv-abc.2".into(),
                files: vec!["C:/work/src/SessionPanel.tsx".into()],
                links: vec!["https://example.com/spec".into()],
            },
            "",
        )
        .unwrap();
    assert_eq!(
        saved.relay.steps[0].brief.as_ref().unwrap().issue,
        "srv-abc.2"
    );
    let mut latest = saved;
    for work in ["gh:example/project#180", "bead:n1:/srv#srv-abc.2"] {
        latest = store
            .patch(
                "brief",
                pre(&latest),
                RelayChange::SetBrief {
                    step_id: latest.relay.steps[0].id.clone(),
                    goal: "Ship".into(),
                    issue: work.into(),
                    repository: String::new(),
                    files: vec![],
                    links: vec![],
                },
                "",
            )
            .unwrap();
    }
}

// Ports the S3 seat and lead cases: roles may repeat, seat settings do not.
#[test]
fn seats_share_a_role_but_keep_settings_and_exactly_one_lead() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.create_relay("team", "Team", "").unwrap();
    let mut edit = store
        .patch(
            "team",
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
    let team = edit.relay.steps[0].clone();
    for (seat, harness, model, effort) in [
        (&team.seats[0], "openai-codex", "", "medium"),
        (&team.seats[1], "claude-code", "opus", "low"),
    ] {
        edit = store
            .patch(
                "team",
                pre(&edit),
                RelayChange::StaffSeat {
                    step_id: team.id.clone(),
                    seat_id: seat.id.clone(),
                    agent: "builder".into(),
                    harness: harness.parse().unwrap(),
                    model: model.into(),
                    effort: effort.parse().unwrap(),
                },
                "",
            )
            .unwrap();
    }
    edit = store
        .patch(
            "team",
            pre(&edit),
            RelayChange::MakeLead {
                step_id: team.id,
                seat_id: team.seats[1].id.clone(),
            },
            "",
        )
        .unwrap();
    let seats = &edit.relay.steps[0].seats;
    assert_eq!(seats[0].agent, "builder");
    assert_eq!(seats[1].agent, "builder");
    assert_eq!(
        (seats[0].harness.as_str(), seats[0].effort.as_str()),
        ("openai-codex", "medium")
    );
    assert_eq!(
        (
            seats[1].harness.as_str(),
            &*seats[1].model,
            seats[1].effort.as_str()
        ),
        ("claude-code", "opus", "low")
    );
    assert_eq!(seats.iter().filter(|seat| seat.lead).count(), 1);
    assert!(seats[1].lead);
    let raw = std::fs::read_to_string(dir.0.join("relays/team.relay.toml")).unwrap();
    for line in raw.lines() {
        if let Some((field, _)) = line.split_once('=') {
            assert!(!field.trim().starts_with("session"), "{line}");
        }
    }
    assert!(!raw.contains("tmux"));
}
