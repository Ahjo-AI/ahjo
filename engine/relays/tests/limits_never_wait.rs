//! Nobody waits for a person when a limit is spent (AH160, ahjo-0fij):
//! authoring, editing and starting a run refuse a limit that waits (`stop`),
//! with an error that names the limit and says what to choose. An older
//! board that already has one still loads, saves its other edits and can
//! change it.
#[allow(dead_code)]
mod run_support;
use ahjo_relay_engine::{AdmissionFailure, Coordinator, LabExecutor, RunSettings, Store};
use ahjo_relay_model::{LimitUpdate, Precondition, RelayChange, RunStart, WhenSpent};
use run_support::Scratch;
use std::collections::BTreeMap;

fn pre(edit: &ahjo_relay_model::Edit) -> Precondition {
    Precondition {
        rev: edit.relay.rev,
        etag: edit.etag.clone(),
    }
}

/// An older board whose one step has a limit that waits when spent.
fn older_board() -> String {
    format!(
        "{}\n[[limit]]\nid = \"lim_try\"\ntitle = \"Twice\"\nscope = \"fmn_work\"\nattempts = 2\nwhen_spent = \"stop\"\n",
        include_str!("parity/runs/relays/solo-lab.relay.toml")
    )
}

fn says_what_to_do(error: &ahjo_relay_engine::Error, board: &str, limit: &str) {
    assert_eq!(error.code, "invalid_when_spent", "{}", error.message);
    assert!(
        error.message.contains(&format!("{board:?}")),
        "{}",
        error.message
    );
    assert!(error.message.contains(limit), "{}", error.message);
    assert!(
        error.message.contains("nobody waits for a person"),
        "{}",
        error.message
    );
}

fn limit(when_spent: WhenSpent) -> RelayChange {
    RelayChange::CreateLimit {
        title: "Twice".into(),
        scope: "fmn_work".into(),
        attempts: Some(2),
        seconds: None,
        warn_seconds: None,
        tokens: None,
        when_spent,
        x: 0,
        y: 0,
    }
}

fn when_spent(id: &str, when_spent: WhenSpent) -> RelayChange {
    RelayChange::UpdateLimit(LimitUpdate {
        id: id.into(),
        when_spent: Some(when_spent),
        ..Default::default()
    })
}

#[test]
fn a_new_limit_cannot_wait_for_a_person() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let edit = store.relay_edit("hello").unwrap();
    let refused = store
        .patch("hello", pre(&edit), limit(WhenSpent::Stop), "")
        .unwrap_err();
    says_what_to_do(&refused, "hello", "Twice");
    let made = store
        .patch("hello", pre(&edit), limit(WhenSpent::Unset), "")
        .unwrap();
    let id = made.relay.limits[0].id.clone();
    let refused = store
        .patch("hello", pre(&made), when_spent(&id, WhenSpent::Stop), "")
        .unwrap_err();
    says_what_to_do(&refused, "hello", "Twice");
    let reread = store.relay_edit("hello").unwrap();
    assert_eq!(reread.etag, made.etag);
    assert_eq!(reread.relay.limits[0].when_spent, WhenSpent::Unset);
}

#[test]
fn a_whole_document_cannot_add_a_limit_that_waits() {
    let dir = Scratch::new();
    let store = Store::new(&dir.0);
    let refused = store
        .apply_document(&older_board(), false)
        .map(|_| ())
        .unwrap_err();
    says_what_to_do(&refused, "hello", "Twice");
    assert!(store.relay_edit("hello").unwrap().relay.limits.is_empty());
}

#[test]
fn an_older_board_keeps_its_waiting_limit_through_other_edits_until_it_changes() {
    let dir = Scratch::new();
    std::fs::write(dir.0.join("relays/hello.relay.toml"), older_board()).unwrap();
    let store = Store::new(&dir.0);
    let edit = store.relay_edit("hello").unwrap();
    let kept = store
        .patch(
            "hello",
            pre(&edit),
            RelayChange::UpdateLimit(LimitUpdate {
                id: "lim_try".into(),
                attempts: Some(3),
                ..Default::default()
            }),
            "",
        )
        .unwrap();
    assert_eq!(kept.relay.limits[0].when_spent, WhenSpent::Stop);
    assert_eq!(kept.relay.limits[0].attempts, Some(3));
    // Saving the whole document as it is keeps it too.
    let exported = store.export_relay("hello").unwrap();
    store.apply_document(&exported, false).unwrap();
    let edit = store.relay_edit("hello").unwrap();
    let failed = store
        .patch(
            "hello",
            pre(&edit),
            when_spent("lim_try", WhenSpent::Fail),
            "",
        )
        .unwrap();
    assert_eq!(failed.relay.limits[0].when_spent, WhenSpent::Fail);
}

#[test]
fn a_run_on_an_older_board_with_a_waiting_limit_does_not_start() {
    let dir = Scratch::new();
    std::fs::write(dir.0.join("relays/hello.relay.toml"), older_board()).unwrap();
    let c = Coordinator::open(&dir.0, RunSettings::default(), Box::new(LabExecutor)).unwrap();
    let request = RunStart {
        relay: "hello".into(),
        input_card_id: "inp_hello".into(),
        expected_rev: 1,
        inputs: BTreeMap::from([("brief".into(), "hello".into())]),
        ..Default::default()
    };
    let refused = c.start_relay(request.clone()).unwrap_err();
    let AdmissionFailure::Refused(error) = refused else {
        panic!("refused for another reason: {refused:?}");
    };
    says_what_to_do(&error, "hello", "Twice");
    // A limit covers one step alone too.
    let refused = c
        .start_step(RunStart {
            input_card_id: String::new(),
            step_id: "fmn_work".into(),
            ..request
        })
        .unwrap_err();
    assert!(
        matches!(&refused, AdmissionFailure::Refused(e) if e.code == "invalid_when_spent"),
        "{refused:?}"
    );
    assert!(c.list(None, false).unwrap().is_empty());
}
