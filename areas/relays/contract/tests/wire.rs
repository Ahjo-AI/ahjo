use ahjo_relays_contract::*;
use ahjo_relays_contract::{commands::*, run_commands::*};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};

fn round<T: Serialize + DeserializeOwned>(v: Value) {
    let parsed: T = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), v);
}

#[test]
fn requests_and_responses_round_trip() {
    round::<RelayCreate>(
        json!({"title":"Demo","slug":"demo","updated_by":"user","example":null,"steps":null,"about":null}),
    );
    round::<RelayDelete>(json!({"relay":"demo","rev":2,"etag":"e"}));
    round::<RelayComment>(
        json!({"relay":"demo","on":"relay","author":"user","text":"hi","etag":"e"}),
    );
    round::<RelayAnnotate>(
        json!({"relay":"demo","on":null,"author":null,"text":"why","etag":null}),
    );
    round::<RelayReply>(
        json!({"relay":"demo","comment_id":"cmt_a","author":"user","text":"hi","reply_id":"rpl_a","delete":false,"etag":"e"}),
    );
    round::<EditLayout>(json!({"cards":[{"id":"a","x":1,"y":2}]}));
    round::<RunAbort>(json!({"run":"r","actor":"user","reason":"stop"}));
    round::<RunLand>(json!({"run":"r","force":true}));
    round::<RunLanded>(json!({"node":"local","landed":true,"notes":["done"]}));
    round::<Vec<AgentSeat>>(
        json!([{"dispatch_id":"d","seat_id":"s","node":"local","session":"s","session_id":"$1","pane":2,"outcome":"","available":true,"waiting":{"state":"waiting","detail":"detail","since":"now","seq":1}}]),
    );
    round::<RelayValidated>(
        json!({"node":"local","valid":true,"summary":"valid","relay_rev":1,"relay_etag":"e","errors":[],"warnings":[],"next":"run"}),
    );
    round::<RelayCommentsListed>(
        json!({"node":"local","comments":{"relay_id":"m","rev":1,"updated_at":"2026-01-01T00:00:00Z","comments":[{"id":"c","kind":"change","on":"relay","open":true,"replies":[{"id":"n","author":"user","created_at":"2026-01-01T00:00:00Z","text":"hello"}]}],"etag":"e"}}),
    );
}

#[test]
fn relay_layout_and_edit_responses_carry_the_stored_shapes() {
    let relay = Relay::parse(
        r#"
schema = 9
id = "m"
slug = "demo"
rev = 2
[[step]]
id = "f"
formation = "solo"
[[step.seat]]
id = "s"
label = "Writer"
"#,
    )
    .unwrap();
    let layout = Layout::parse(
        r#"
schema = 5
relay_id = "m"
relay_rev = 2
[[card]]
id = "f"
x = 10
y = 20
"#,
    )
    .unwrap();
    let relay_value = serde_json::to_value(&relay).unwrap();
    let layout_value = serde_json::to_value(&layout).unwrap();
    let response = serde_json::to_value(RelayDefinition {
        node: "local".into(),
        relay: relay.clone(),
        etag: "m2".into(),
    })
    .unwrap();
    assert_eq!(
        response,
        json!({"node":"local","relay":relay_value,"etag":"m2"})
    );
    round::<RelayDefinition>(response);
    let response = serde_json::to_value(LayoutShown {
        node: "local".into(),
        layout: layout.clone(),
        etag: "l2".into(),
    })
    .unwrap();
    assert_eq!(
        response,
        json!({"node":"local","layout":layout_value,"etag":"l2"})
    );
    round::<LayoutShown>(response);
    let edit = RelayEdited {
        definition: RelayDefinition {
            node: "local".into(),
            relay,
            etag: "m2".into(),
        },
        layout,
        layout_etag: "l2".into(),
        added: None,
    };
    let response = serde_json::to_value(edit).unwrap();
    assert_eq!(
        response,
        json!({"node":"local","relay":relay_value,"etag":"m2","layout":layout_value,"layout_etag":"l2"})
    );
    round::<RelayEdited>(response);
}

#[test]
fn patch_and_frames_round_trip() {
    let edit: RelayEdit = serde_json::from_value(json!({
        "relay": "draft",
        "rev": 2,
        "changes": [{"create_gate":{"title":"Review","kinds":["user"]}}],
    }))
    .unwrap();
    assert!(matches!(
        edit.changes.0.as_slice(),
        [RelayChange::CreateGate { .. }]
    ));
    // The one revision is the edit's own; the old spellings are refused.
    for old in [
        json!({"relay":"draft","rev":2,"change":{"title":"New"}}),
        json!({"relay":"draft","rev":2,"changes":[{"title":"New","expected_rev":2}]}),
        json!({"relay":"draft","rev":2,"changes":[{"create_gate":{"title":"R","expected_rev":2}}]}),
        json!({"relay":"draft","changes":[{"title":"New"}]}),
    ] {
        assert!(
            serde_json::from_value::<RelayEdit>(old.clone()).is_err(),
            "{old}"
        );
    }
    for value in [false, true] {
        assert_eq!(Watch::decode(&Watch(value).encode()), Some(Watch(value)));
    }
    assert_eq!(Watch::decode(&[]), None);
    round::<RelaySnapshot>(
        json!({"relays":[{"slug":"demo","id":"m","title":"Demo","rev":1,"steps":3}]}),
    );
}

/// The runs frame is the plain list while every run was read, as it was before
/// it could say otherwise, and an object while one was not.
#[test]
fn the_snapshots_say_what_was_not_read() {
    let runs = |v: Value| {
        let read = RunsRead::decode(v.to_string().as_bytes()).unwrap();
        assert_eq!(serde_json::to_value(&read).unwrap(), v);
        read
    };
    assert!(matches!(runs(json!([])), RunsRead::All(_)));
    assert!(matches!(
        runs(json!({"runs":[],"unread":[{"run_id":"run_a","why":"cut off"}]})),
        RunsRead::Part { .. }
    ));
    assert!(matches!(
        runs(json!({"error":"denied"})),
        RunsRead::Failed { .. }
    ));
    assert!(RunsRead::decode(b"{}").is_err());

    let relays = |v: Value| {
        let read = RelaysRead::decode(v.to_string().as_bytes()).unwrap();
        assert_eq!(serde_json::to_value(&read).unwrap(), v);
        read
    };
    let listed = json!({"relays":[{"slug":"demo","id":"m","title":"Demo","rev":1,"steps":3}]});
    assert!(matches!(relays(listed), RelaysRead::All(_)));
    assert!(matches!(
        relays(json!({"error":"denied"})),
        RelaysRead::Failed { .. }
    ));
    assert!(RelaysRead::decode(b"{}").is_err());
}

#[test]
fn rejected_start_keeps_every_engine_finding() {
    let findings = json!([{"code":"missing_input","card_id":"input","message":"required"},{"code":"missing_file","card_id":"step","message":"missing","path":"brief.md"}]);
    let error = ahjo_core::Error::new(
        error::RUN_ADMISSION_FAILED,
        format!("run admission failed: {findings}"),
    );
    assert_eq!(
        serde_json::to_value(admission_findings(&error).unwrap()).unwrap(),
        findings
    );
    assert!(admission_findings(&ahjo_core::Error::new("not_found", "missing")).is_none());
}

#[test]
fn remaining_envelopes_and_queries_round_trip() {
    round::<RunList>(json!({"relay":"demo"}));
    let show = RunShow {
        run: "r".into(),
        step: Some("f".into()),
        attempts: true,
        relay: true,
        ..Default::default()
    };
    let show_value = serde_json::to_value(show).unwrap();
    assert_eq!(show_value["attempts"], true);
    assert_eq!(show_value["relay"], true);
    assert_eq!(show_value["step"], "f");
    round::<RunShow>(show_value);
    round::<RelayRepositories>(json!({}));
    round::<RelayRepositoriesListed>(json!({"node":"local","repositories":["main"]}));
    round::<EditLayout>(json!({"arrange":true}));
    round::<EditLayout>(json!({"wires":[{"id":"w","lane":"top"}]}));
    round::<LayoutShown>(
        json!({"node":"local","layout":{"schema":5,"relay_id":"m","relay_rev":1,"card":[],"wire":[]},"etag":"e"}),
    );
}

#[test]
fn comments_on_one_thing_keep_their_order_and_say_which_are_open() {
    let reply = |id: &str, resolves: bool| Reply {
        id: id.into(),
        author: "user".into(),
        created_at: "2026-01-01T00:00:00Z".into(),
        text: id.into(),
        resolves,
        ..Default::default()
    };
    let comment = |id: &str, kind, on: &str, replies| Comment {
        id: id.into(),
        kind,
        on: on.into(),
        replies,
    };
    let comments = Comments {
        relay_id: "m".into(),
        comments: vec![
            comment("a", CommentKind::Change, "f", vec![reply("1", false)]),
            comment(
                "b",
                CommentKind::Annotation,
                "relay",
                vec![reply("2", false)],
            ),
            comment(
                "c",
                CommentKind::Change,
                "f",
                vec![reply("3", false), reply("4", true)],
            ),
            comment(
                "d",
                CommentKind::Change,
                "f:seat_a",
                vec![reply("5", false), reply("6", true)],
            ),
            comment("e", CommentKind::Annotation, "g", vec![reply("7", false)]),
            comment("h", CommentKind::Change, "k", vec![reply("8", true)]),
        ],
        ..Default::default()
    };
    let document = document::CommentsDocument::from_comments(comments, "e".into());
    let on_f: Vec<_> = document.on("f").map(|c| (c.id.as_str(), c.open)).collect();
    assert_eq!(on_f, [("a", true), ("c", false)]);
    assert!(!document.on("relay").next().unwrap().open);
    // A card's seats and ports are read with it.
    assert_eq!(
        (document.replies_on("f"))
            .map(|(_, r)| r.id.as_str())
            .collect::<Vec<_>>(),
        ["1", "3", "4", "5", "6"]
    );
    // Done means every change asked for is resolved; an annotation alone
    // asks for nothing.
    assert_eq!(
        ["f", "g", "k", "none"].map(|card| document.resolved_on(card)),
        [false, false, true, false]
    );
    assert_eq!(document.comment_of("4").unwrap().id, "c");
    assert_eq!(document.updated_at, "0001-01-01T00:00:00Z");
}
