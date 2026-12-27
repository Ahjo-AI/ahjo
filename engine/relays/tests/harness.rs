use ahjo_relay_engine::{
    Antigravity, Claude, Codex, Freehand, Grok, HarnessAdapter, Pi, Pointer, SeatBinding, Shell,
    TokenUsage, TranscriptRoots, TurnState,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn fixture(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/harness")
        .join(path)
}
fn pointer(name: &str, path: PathBuf) -> Pointer {
    Pointer {
        text: format!(
            "Read the file /work/briefs/{name}.md and execute it exactly; it is your whole brief."
        ),
        cwd: "/work".into(),
        binding: Some(
            if path
                .file_name()
                .is_some_and(|name| name.to_string_lossy().starts_with("codex"))
            {
                SeatBinding {
                    model: "gpt-6-astra".into(),
                    effort: "low".into(),
                }
            } else {
                SeatBinding {
                    model: "opus".into(),
                    effort: "medium".into(),
                }
            },
        ),
        transcript: Some(path),
        ..Pointer::default()
    }
}
#[test]
fn user_turn_fixtures_complete_only_after_native_end() {
    for (adapter, cases) in [
        (
            &Claude as &dyn HarnessAdapter,
            vec![
                ("claude-user-queued-mid-tool", "midtool"),
                ("claude-user-after-answer", "afteranswer"),
                ("claude-user-chat-then-sentinel", "chat"),
                ("claude-background-then-user", "midturn"),
            ],
        ),
        (
            &Codex as &dyn HarnessAdapter,
            vec![
                ("codex-user-steers-mid-turn", "midturn"),
                ("codex-user-after-answer", "afteranswer"),
                ("codex-user-chat-then-sentinel", "chat"),
            ],
        ),
    ] {
        for (name, brief) in cases {
            let p = pointer(brief, fixture(&format!("seats/{name}.jsonl")));
            let result = adapter
                .turn(&TranscriptRoots::default(), &p, "run_fixture")
                .unwrap();
            assert!(
                matches!(result.state, TurnState::Completed { .. }),
                "{name}: {result:?}"
            );
            assert!(result.user_turns > 0, "{name}");
        }
    }
}
#[test]
fn unfinished_and_foreign_sentinel_wait_and_model_switch_errors() {
    for (adapter, id) in [
        (&Claude as &dyn HarnessAdapter, "claude"),
        (&Codex as &dyn HarnessAdapter, "codex"),
    ] {
        for (name, brief) in [
            ("no-sentinel", "nosentinel"),
            ("other-run-sentinel", "otherrun"),
        ] {
            let p = pointer(brief, fixture(&format!("seats/{id}-{name}.jsonl")));
            assert_eq!(
                adapter
                    .turn(&TranscriptRoots::default(), &p, "run_fixture")
                    .unwrap()
                    .state,
                TurnState::EndedWithoutSentinel
            );
        }
        let p = pointer("model", fixture(&format!("seats/{id}-model-switch.jsonl")));
        assert!(
            adapter
                .turn(&TranscriptRoots::default(), &p, "run_fixture")
                .is_err()
        );
    }
}
/// A seat that stops to ask its user something has its question in the
/// block, so its harness's record keeps the last reply (ahjo-qgx).
#[test]
fn a_turn_that_ended_without_the_done_line_keeps_the_agent_s_last_reply() {
    for (adapter, id) in [
        (&Claude as &dyn HarnessAdapter, "claude"),
        (&Codex as &dyn HarnessAdapter, "codex"),
    ] {
        let p = pointer(
            "nosentinel",
            fixture(&format!("seats/{id}-no-sentinel.jsonl")),
        );
        let turn = adapter
            .turn(&TranscriptRoots::default(), &p, "run_fixture")
            .unwrap();
        assert_eq!(turn.state, TurnState::EndedWithoutSentinel, "{id}");
        assert_eq!(turn.last_reply, "hello", "{id}");
    }

    // A turn that background work ended keeps the reply that ended the
    // turn, not what was said as the work started.
    let temp = std::env::temp_dir().join(format!("ahjo-qgx-claude-{}", std::process::id()));
    fs::create_dir_all(&temp).unwrap();
    let path = temp.join("session.jsonl");
    let row = |body: serde_json::Value| {
        let mut row = serde_json::json!({"cwd":"/work","sessionId":"claude-qgx","timestamp":"2026-12-01T10:00:00Z"});
        row.as_object_mut()
            .unwrap()
            .extend(body.as_object().unwrap().clone());
        row.to_string()
    };
    let p = pointer("background", path.clone());
    let rows = [
        row(
            serde_json::json!({"type":"user","origin":{"kind":"human"},"promptSource":"typed","message":{"role":"user","content":p.text}}),
        ),
        row(
            serde_json::json!({"type":"assistant","message":{"role":"assistant","model":"claude-opus-5","stop_reason":"tool_use","content":[
            {"type":"text","text":"Starting the build in the background."},
            {"type":"tool_use","id":"toolu_qgx","name":"Bash","input":{"command":"make","run_in_background":true}}]}}),
        ),
        row(
            serde_json::json!({"type":"user","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"toolu_qgx","content":"started"}]}}),
        ),
        row(
            serde_json::json!({"type":"assistant","message":{"role":"assistant","model":"claude-opus-5","stop_reason":"end_turn","content":[{"type":"text","text":"Should I wait for the build, or go on?"}]}}),
        ),
        row(
            serde_json::json!({"type":"queue-operation","operation":"enqueue","content":"<task-notification>\n<task-id>qgx</task-id>\n<tool-use-id>toolu_qgx</tool-use-id>\n<status>completed</status>\n</task-notification>"}),
        ),
    ];
    fs::write(&path, rows.join("\n") + "\n").unwrap();
    let turn = Claude
        .turn(&TranscriptRoots::default(), &p, "run_fixture")
        .unwrap();
    assert_eq!(turn.state, TurnState::EndedWithoutSentinel, "{turn:?}");
    assert_eq!(turn.last_reply, "Should I wait for the build, or go on?");
    fs::remove_dir_all(temp).unwrap();

    let question = "Should I free host memory, or will you?";
    let temp = std::env::temp_dir().join(format!("ahjo-qgx-pi-{}", std::process::id()));
    fs::create_dir_all(&temp).unwrap();
    let path = temp.join("session.jsonl");
    fs::write(
        &path,
        format!(
            "{{\"type\":\"session\",\"id\":\"s\",\"cwd\":\"/work\"}}\n{{\"type\":\"message\",\"message\":{{\"role\":\"user\",\"content\":\"pointer\"}}}}\n{{\"type\":\"message\",\"message\":{{\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"{question}\"}}],\"stopReason\":\"stop\"}}}}\n"
        ),
    )
    .unwrap();
    let p = Pointer {
        text: "pointer".into(),
        cwd: "/work".into(),
        transcript: Some(path),
        binding: Some(SeatBinding::default()),
        ..Pointer::default()
    };
    let turn = Pi.turn(&TranscriptRoots::default(), &p, "run_1").unwrap();
    assert_eq!(turn.state, TurnState::EndedWithoutSentinel);
    assert_eq!(turn.last_reply, question);
    fs::remove_dir_all(temp).unwrap();

    let root = std::env::temp_dir().join(format!("ahjo-qgx-grok-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let session = root.join("sessions").join("%2Fwork").join("sess");
    let rows = [
        grok_row(
            "user_message_chunk",
            r#""content":{"type":"text","text":"pointer"},"_meta":{"modelId":"grok-4.7"}"#,
        ),
        grok_row(
            "agent_message_chunk",
            r#""content":{"type":"text","text":"Should I free host memory, "}"#,
        ),
        grok_row(
            "agent_message_chunk",
            r#""content":{"type":"text","text":"or will you?"}"#,
        ),
        grok_row(
            "turn_completed",
            r#""stop_reason":"end_turn","usage":{"inputTokens":1,"outputTokens":1}"#,
        ),
    ];
    grok_session(
        &session,
        "/work",
        "low",
        "grok-4.7",
        &(rows.join("\n") + "\n"),
    );
    let p = Pointer {
        text: "pointer".into(),
        cwd: "/work".into(),
        transcript: Some(session.join("updates.jsonl")),
        binding: Some(SeatBinding {
            model: "grok-4.7".into(),
            effort: "low".into(),
        }),
        ..Pointer::default()
    };
    let turn = Grok.turn(&TranscriptRoots::default(), &p, "run_1").unwrap();
    assert_eq!(turn.state, TurnState::EndedWithoutSentinel);
    assert_eq!(turn.last_reply, question);
    fs::remove_dir_all(root).unwrap();

    // Another run's done line does not end this one; it is what was said.
    let (root, path) = antigravity_root("qgx", 14, &[]);
    let turn = Antigravity
        .turn(
            &TranscriptRoots::default(),
            &antigravity_pointer(ANTIGRAVITY_BRIEF, Some(path)),
            "run_other",
        )
        .unwrap();
    assert_eq!(turn.state, TurnState::EndedWithoutSentinel);
    assert!(
        turn.last_reply
            .ends_with("<<<AHJO-DONE run-id=run_z81 status=ok>>>"),
        "{turn:?}"
    );
    fs::remove_dir_all(root).unwrap();
}
/// A subagent on another model than its agent's spends under its own name.
#[test]
fn a_claude_turns_tokens_are_told_by_model_where_two_spent_them() {
    let mut p = pointer("unused", fixture("tokens/claude-subagent-session.jsonl"));
    p.text =
        "Read the file /work/sa/brief.md and execute it exactly; it is your whole brief.".into();
    assert!(Claude.tokens_by_model(&p).unwrap().is_empty(), "one model");

    let dir = std::env::temp_dir().join(format!("ahjo-by-model-{}", std::process::id()));
    let agents = dir.join("session/subagents");
    fs::create_dir_all(&agents).unwrap();
    let main = dir.join("session.jsonl");
    fs::copy(fixture("tokens/claude-subagent-session.jsonl"), &main).unwrap();
    let sub = fixture("tokens/claude-subagent-session/subagents/agent-fixture.jsonl");
    let sub = fs::read_to_string(sub).unwrap();
    fs::write(
        agents.join("agent-fixture.jsonl"),
        sub.replace("claude-haiku-4-5-20251001", "claude-other"),
    )
    .unwrap();
    p.transcript = Some(main);
    let spent = Claude.tokens_by_model(&p).unwrap();
    let models: Vec<&str> = spent.keys().map(String::as_str).collect();
    assert_eq!(models, ["claude-haiku-4-5-20251001", "claude-other"]);
    let total = Claude.tokens_since(&p).unwrap();
    assert_eq!(spent.values().map(|u| u.output).sum::<i64>(), total.output);
    assert_eq!(spent.values().map(|u| u.input).sum::<i64>(), total.input);
    fs::remove_dir_all(dir).unwrap();
}
#[test]
fn token_readers_count_the_recorded_transcripts() {
    let mut p = pointer("unused", fixture("tokens/claude-subagent-session.jsonl"));
    p.text =
        "Read the file /work/sa/brief.md and execute it exactly; it is your whole brief.".into();
    assert_eq!(
        Claude.tokens_since(&p).unwrap(),
        TokenUsage {
            input: 44,
            cache_write: 24988,
            cache_read: 74213,
            output: 574
        }
    );
    p.transcript = Some(fixture("tokens/codex-two-turns.jsonl"));
    p.text =
        "Read the file /work/cx2/brief.md and execute it exactly; it is your whole brief.".into();
    assert_eq!(
        Codex.tokens_since(&p).unwrap(),
        TokenUsage {
            input: 3834,
            cache_write: 0,
            cache_read: 47616,
            output: 66
        }
    );
}
#[test]
fn pi_native_stop_and_tokens() {
    let temp = std::env::temp_dir().join(format!("ahjo-104-pi-test-{}", std::process::id()));
    fs::create_dir_all(&temp).unwrap();
    let path = temp.join("session.jsonl");
    let p = Pointer {
        text: "pointer".into(),
        cwd: "/work".into(),
        transcript: Some(path.clone()),
        binding: Some(SeatBinding::default()),
        ..Pointer::default()
    };
    let head = "{\"type\":\"session\",\"id\":\"s\",\"cwd\":\"/work\"}\n{\"type\":\"message\",\"message\":{\"role\":\"user\",\"content\":\"pointer\"}}\n";
    for stop in ["toolUse", "length", "error", "aborted", "stop"] {
        let body = format!(
            "{{\"type\":\"message\",\"message\":{{\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"<<<AHJO-DONE run-id=run_1 status=ok>>>\"}}],\"stopReason\":\"{stop}\",\"usage\":{{\"input\":10,\"output\":20,\"cacheRead\":100,\"cacheWrite\":5}}}}}}\n"
        );
        fs::write(&path, format!("{head}{body}")).unwrap();
        let result = Pi.turn(&TranscriptRoots::default(), &p, "run_1").unwrap();
        assert_eq!(
            matches!(result.state, TurnState::Completed { .. }),
            stop == "stop"
        );
        assert_eq!(
            Pi.tokens_since(&p).unwrap(),
            TokenUsage {
                input: 10,
                output: 20,
                cache_read: 100,
                cache_write: 5
            }
        );
    }
    fs::remove_dir_all(temp).unwrap();
}

fn grok_session(dir: &Path, cwd: &str, effort: &str, model: &str, rows: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("summary.json"),
        serde_json::json!({
            "info": {"id": "sess", "cwd": cwd},
            "reasoning_effort": effort,
            "current_model_id": model
        })
        .to_string(),
    )
    .unwrap();
    fs::write(dir.join("updates.jsonl"), rows).unwrap();
}

fn grok_row(kind: &str, extra: &str) -> String {
    let mut update: serde_json::Value = serde_json::from_str(&format!("{{{extra}}}"))
        .unwrap_or_else(|error| {
            panic!("row {kind} ({extra}): {error}");
        });
    update["sessionUpdate"] = kind.into();
    serde_json::json!({
        "method": "session/update",
        "params": {"sessionId": "sess", "update": update}
    })
    .to_string()
}

#[test]
fn grok_native_turn_waits_for_turn_completed_and_counts_usage() {
    let root = std::env::temp_dir().join(format!("ahjo-7en-grok-turn-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let cwd = "/work";
    let session = root.join("sessions").join("%2Fwork").join("sess");
    let user = grok_row(
        "user_message_chunk",
        r#""content":{"type":"text","text":"pointer"},"_meta":{"modelId":"grok-4.7"}"#,
    );
    let answer = grok_row(
        "agent_message_chunk",
        r#""content":{"type":"text","text":"<<<AHJO-DONE run-id=run_1 status=ok>>>"}"#,
    );
    let done = grok_row(
        "turn_completed",
        r#""stop_reason":"end_turn","usage":{"inputTokens":100,"outputTokens":5,"cachedReadTokens":40,"cacheCreationTokens":10}"#,
    );
    grok_session(
        &session,
        cwd,
        "low",
        "grok-4.7",
        &format!("{user}\n{answer}\n"),
    );
    let path = session.join("updates.jsonl");
    let pointer = Pointer {
        text: "pointer".into(),
        cwd: cwd.into(),
        transcript: Some(path.clone()),
        binding: Some(SeatBinding {
            model: "grok-4.7".into(),
            effort: "low".into(),
        }),
        ..Pointer::default()
    };
    let pending = Grok
        .turn(&TranscriptRoots::default(), &pointer, "run_1")
        .unwrap();
    assert!(pending.consumed);
    assert_eq!(pending.state, TurnState::Pending);
    fs::write(&path, format!("{user}\n{answer}\n{done}\n")).unwrap();
    let result = Grok
        .turn(&TranscriptRoots::default(), &pointer, "run_1")
        .unwrap();
    assert!(matches!(result.state, TurnState::Completed { .. }));
    assert_eq!(
        Grok.tokens_since(&pointer).unwrap(),
        TokenUsage {
            input: 50,
            cache_write: 10,
            cache_read: 40,
            output: 5
        }
    );
    let again = grok_row(
        "turn_completed",
        r#""stop_reason":"end_turn","usage":{"inputTokens":20,"outputTokens":3,"cachedReadTokens":0,"cacheCreationTokens":0}"#,
    );
    fs::write(&path, format!("{user}\n{answer}\n{done}\n{again}\n")).unwrap();
    assert_eq!(
        Grok.tokens_since(&pointer).unwrap(),
        TokenUsage {
            input: 70,
            cache_write: 10,
            cache_read: 40,
            output: 8
        }
    );
    for (stop, completed) in [
        ("max_tokens", false),
        ("cancelled", false),
        ("end_turn", true),
    ] {
        let end = grok_row(
            "turn_completed",
            &format!(r#""stop_reason":"{stop}","usage":{{"inputTokens":1,"outputTokens":1}}"#),
        );
        fs::write(&path, format!("{user}\n{answer}\n{end}\n")).unwrap();
        let turn = Grok
            .turn(&TranscriptRoots::default(), &pointer, "run_1")
            .unwrap();
        assert_eq!(
            matches!(turn.state, TurnState::Completed { .. }),
            completed,
            "{stop}"
        );
        if stop == "cancelled" {
            assert!(turn.user_turns >= 1, "{turn:?}");
        }
    }
    let later = grok_row(
        "user_message_chunk",
        r#""content":{"type":"text","text":"user"},"_meta":{"modelId":"grok-4.7"}"#,
    );
    let plain = grok_row(
        "agent_message_chunk",
        r#""content":{"type":"text","text":"working"}"#,
    );
    let quiet = grok_row(
        "turn_completed",
        r#""stop_reason":"end_turn","usage":{"inputTokens":1,"outputTokens":1}"#,
    );
    fs::write(
        &path,
        format!("{user}\n{plain}\n{quiet}\n{later}\n{answer}\n{done}\n"),
    )
    .unwrap();
    let steered = Grok
        .turn(&TranscriptRoots::default(), &pointer, "run_1")
        .unwrap();
    assert!(matches!(steered.state, TurnState::Completed { .. }));
    assert!(steered.user_turns >= 1);
    let switched = grok_row(
        "user_message_chunk",
        r#""content":{"type":"text","text":"user"},"_meta":{"modelId":"grok-4.5"}"#,
    );
    fs::write(&path, format!("{user}\n{switched}\n")).unwrap();
    assert!(
        Grok.turn(&TranscriptRoots::default(), &pointer, "run_1")
            .is_err()
    );
    grok_session(
        &session,
        cwd,
        "high",
        "grok-4.7",
        &format!("{user}\n{answer}\n{done}\n"),
    );
    assert!(
        Grok.turn(&TranscriptRoots::default(), &pointer, "run_1")
            .unwrap_err()
            .message
            .contains("does not match")
    );
    let found = Pointer {
        text: "pointer".into(),
        cwd: cwd.into(),
        binding: Some(SeatBinding {
            model: "grok-4.7".into(),
            effort: "low".into(),
        }),
        ..Pointer::default()
    };
    grok_session(
        &session,
        cwd,
        "low",
        "grok-4.7",
        &format!("{user}\n{answer}\n{done}\n"),
    );
    let roots = TranscriptRoots {
        grok: root.join("sessions"),
        ..TranscriptRoots::default()
    };
    assert!(matches!(
        Grok.turn(&roots, &found, "run_1").unwrap().state,
        TurnState::Completed { .. }
    ));
    let long = format!("/work/{}", "a".repeat(300));
    let slug = root.join("sessions").join("slug");
    grok_session(
        &slug.join("sess"),
        &long,
        "low",
        "grok-4.7",
        &format!("{user}\n{answer}\n{done}\n"),
    );
    fs::write(slug.join(".cwd"), &long).unwrap();
    let long_pointer = Pointer {
        cwd: long.into(),
        ..found.clone()
    };
    assert!(matches!(
        Grok.turn(&roots, &long_pointer, "run_1").unwrap().state,
        TurnState::Completed { .. }
    ));
    fs::remove_dir_all(root).unwrap();
}

/// Antigravity's folder with one conversation in it, holding the first
/// `rows` of the recorded transcript and then `extra`.
fn antigravity_root(name: &str, rows: usize, extra: &[&str]) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("ahjo-z81-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let logs = root.join("brain/conv-1/.system_generated/logs");
    fs::create_dir_all(&logs).unwrap();
    let recorded = fs::read_to_string(fixture("real/antigravity.jsonl")).unwrap();
    let mut text: String = recorded
        .lines()
        .take(rows)
        .map(|row| format!("{row}\n"))
        .collect();
    for row in extra {
        text.push_str(row);
        text.push('\n');
    }
    let path = logs.join("transcript_full.jsonl");
    fs::write(&path, text).unwrap();
    (root, path)
}

fn antigravity_pointer(text: &str, transcript: Option<PathBuf>) -> Pointer {
    Pointer {
        text: text.into(),
        cwd: "/work".into(),
        transcript,
        binding: Some(SeatBinding {
            model: "gemini-4-hydrogen".into(),
            effort: "low".into(),
        }),
        ..Pointer::default()
    }
}

const ANTIGRAVITY_BRIEF: &str =
    "Read the file /work/briefs/b1.md and execute it exactly; it is your whole brief.";

#[test]
fn antigravity_turn_ends_at_a_response_without_tool_calls_and_counts_usage() {
    let (root, path) = antigravity_root("turn", 14, &[]);
    let roots = TranscriptRoots {
        antigravity: root.clone(),
        ..TranscriptRoots::default()
    };
    // Found through the folder agy last opened a conversation in.
    fs::create_dir_all(root.join("cache")).unwrap();
    fs::write(
        root.join("cache/last_conversations.json"),
        r#"{"/elsewhere":"conv-2","/work":"conv-1"}"#,
    )
    .unwrap();
    let pointer = antigravity_pointer(ANTIGRAVITY_BRIEF, None);
    let turn = Antigravity.turn(&roots, &pointer, "run_z81").unwrap();
    assert!(turn.consumed);
    assert_eq!(turn.session_id, "conv-1");
    assert_eq!(turn.model, "gemini-4-hydrogen-low");
    assert_eq!(turn.effort, "low");
    assert_eq!(turn.transcript.as_deref(), Some(path.as_path()));
    let TurnState::Completed { text } = &turn.state else {
        panic!("not completed: {:?}", turn.state);
    };
    assert!(text.ends_with("<<<AHJO-DONE run-id=run_z81 status=ok>>>"));
    // Another run's done line does not end this one.
    assert_eq!(
        Antigravity
            .turn(&roots, &pointer, "run_other")
            .unwrap()
            .state,
        TurnState::EndedWithoutSentinel
    );
    // The usage of the three model responses after the brief.
    let pinned = antigravity_pointer(ANTIGRAVITY_BRIEF, Some(path.clone()));
    assert_eq!(
        Antigravity.tokens_since(&pinned).unwrap(),
        TokenUsage {
            input: 16879 + 2353 + 2457,
            cache_write: 0,
            cache_read: 14830 + 15134,
            output: 143 + 176 + 162,
        }
    );
    // A seat set to another effort did not run this turn.
    let medium = Pointer {
        binding: Some(SeatBinding {
            model: "gemini-4-hydrogen".into(),
            effort: "medium".into(),
        }),
        ..pinned.clone()
    };
    assert!(Antigravity.turn(&roots, &medium, "run_z81").is_err());
    // The id `agy models` lists for the effort is the same model.
    let named = Pointer {
        binding: Some(SeatBinding {
            model: "gemini-4-hydrogen-low".into(),
            effort: "low".into(),
        }),
        ..pinned
    };
    assert!(matches!(
        Antigravity.turn(&roots, &named, "run_z81").unwrap().state,
        TurnState::Completed { .. }
    ));
    // A conversation of another folder is not read.
    let elsewhere = Pointer {
        cwd: "/elsewhere".into(),
        ..pointer
    };
    assert!(
        !Antigravity
            .turn(&roots, &elsewhere, "run_z81")
            .unwrap()
            .consumed
    );
    fs::remove_dir_all(root).unwrap();
}

/// An account kept for one use runs in a data folder beside the main one.
#[test]
fn antigravity_turn_is_found_in_an_accounts_own_data_folder() {
    let (base, _) = antigravity_root("own-folder", 0, &[]);
    let (made, _) = antigravity_root("own-folder-made", 14, &[]);
    fs::create_dir_all(base.join("antigravity-cli")).unwrap();
    let own = base.join("agy-own");
    fs::rename(made, &own).unwrap();
    fs::create_dir_all(own.join("cache")).unwrap();
    fs::write(
        own.join("cache/last_conversations.json"),
        r#"{"/work":"conv-1"}"#,
    )
    .unwrap();
    let roots = TranscriptRoots {
        antigravity: base.join("antigravity-cli"),
        ..TranscriptRoots::default()
    };
    let turn = Antigravity
        .turn(
            &roots,
            &antigravity_pointer(ANTIGRAVITY_BRIEF, None),
            "run_z81",
        )
        .unwrap();
    assert!(matches!(turn.state, TurnState::Completed { .. }));
    assert!(turn.transcript.unwrap().starts_with(&own));
    fs::remove_dir_all(base).unwrap();
}

#[test]
fn antigravity_turn_waits_through_tool_calls_background_tasks_and_user_turns() {
    // Mid-turn: the last response called tools.
    let (root, path) = antigravity_root("midturn", 12, &[]);
    let pointer = antigravity_pointer(ANTIGRAVITY_BRIEF, Some(path));
    let roots = TranscriptRoots::default();
    let turn = Antigravity.turn(&roots, &pointer, "run_z81").unwrap();
    assert!(turn.consumed);
    assert_eq!(turn.state, TurnState::Pending);
    fs::remove_dir_all(root).unwrap();

    // The first recorded turn left `sleep 10` running and said so: not
    // done, and not stopped either, until the task reports back.
    let first = "Run the shell command 'sleep 10' and then reply with: done";
    for (rows, state) in [
        (2, TurnState::Pending),
        (5, TurnState::BackgroundWork),
        (6, TurnState::Pending),
        (7, TurnState::EndedWithoutSentinel),
    ] {
        let (root, path) = antigravity_root("background", rows, &[]);
        let turn = Antigravity
            .turn(&roots, &antigravity_pointer(first, Some(path)), "run_z81")
            .unwrap();
        assert_eq!(turn.state, state, "after {rows} rows");
        fs::remove_dir_all(root).unwrap();
    }

    // The user typed while the brief ran.
    let (root, path) = antigravity_root(
        "user",
        11,
        &[
            r#"{"step_index":11,"source":"USER_EXPLICIT","type":"USER_INPUT","status":"DONE","content":"<USER_REQUEST>\nalso check the notes\n</USER_REQUEST>"}"#,
        ],
    );
    let turn = Antigravity
        .turn(
            &roots,
            &antigravity_pointer(ANTIGRAVITY_BRIEF, Some(path)),
            "run_z81",
        )
        .unwrap();
    assert_eq!(turn.user_turns, 1);
    assert_eq!(turn.state, TurnState::EndedWithoutSentinel);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn antigravity_finds_an_older_conversation_of_the_folder_in_its_metadata() {
    let (root, _) = antigravity_root("metadata", 14, &[]);
    fs::create_dir_all(root.join("cache")).unwrap();
    // A later conversation took the folder's place in `last_conversations`.
    fs::write(
        root.join("cache/last_conversations.json"),
        r#"{"/work":"conv-9"}"#,
    )
    .unwrap();
    fs::write(
        root.join("cache/conversation_metadata.json"),
        r#"{"conversations":{"conv-1":{"summary":{"ID":"conv-1","WorkspaceURIs":["file:///work"]}},"conv-3":{"summary":{"WorkspaceURIs":["file:///work%20two"]}}}}"#,
    )
    .unwrap();
    let roots = TranscriptRoots {
        antigravity: root.clone(),
        ..TranscriptRoots::default()
    };
    let turn = Antigravity
        .turn(
            &roots,
            &antigravity_pointer(ANTIGRAVITY_BRIEF, None),
            "run_z81",
        )
        .unwrap();
    assert_eq!(turn.session_id, "conv-1");
    assert!(matches!(turn.state, TurnState::Completed { .. }));
    fs::remove_dir_all(root).unwrap();
}

fn plain_screen(rows: &[&str]) -> ahjo_term::Screen {
    use ahjo_term::{Cell, Color, Cursor, Screen};
    Screen {
        rows: rows
            .iter()
            .map(|row| {
                row.chars()
                    .map(|c| Cell {
                        text: c.to_string(),
                        width: 1,
                        foreground: Color::Default,
                        background: Color::Default,
                        bold: false,
                        dim: false,
                        italic: false,
                        inverse: false,
                    })
                    .collect()
            })
            .collect(),
        cursor: Cursor {
            row: 0,
            column: 0,
            visible: false,
        },
    }
}

#[test]
fn antigravity_trusts_the_seat_folder_only_with_yes_chosen() {
    let mut rows = vec![
        "Do you trust the contents of this project?",
        "",
        "Antigravity CLI requires permission to read, edit, and execute files here.",
        "",
        "> Yes, I trust this folder",
        "  No, exit",
        "",
        "  ↑/↓ Navigate · enter Confirm",
    ];
    let keys = |rows: &[&str]| Antigravity.trust_dialog(&plain_screen(rows)).map(|k| k.0);
    assert_eq!(keys(&rows).as_deref(), Some("Enter"));
    rows[4] = "  Yes, I trust this folder";
    rows[5] = "> No, exit";
    assert_eq!(keys(&rows).as_deref(), Some("Up"));
    assert_eq!(
        keys(&["─────", "> hello", "─────", "? for shortcuts"]),
        None
    );
}

#[test]
fn launch_quotes_both_shells_and_trusts_only_this_launch() {
    let binding = SeatBinding {
        model: "model'with quote".into(),
        effort: "high".into(),
    };
    let roots = TranscriptRoots {
        pi: "/sessions".into(),
        ..TranscriptRoots::default()
    };
    for shell in [Shell::Posix, Shell::PowerShell] {
        for adapter in [
            &Claude as &dyn HarnessAdapter,
            &Codex,
            &Pi,
            &Grok,
            &Antigravity,
            &Freehand,
        ] {
            let cmd = adapter
                .launch(&binding, Path::new("/work/a'b"), shell, &roots)
                .unwrap()
                .command;
            assert!(cmd.contains("high"));
            assert!(cmd.contains("model"));
            if shell == Shell::PowerShell {
                assert!(cmd.contains("''"));
            } else {
                assert!(cmd.contains("'\\''"));
            }
        }
        assert!(
            Codex
                .launch(&binding, Path::new("/work/a'b"), shell, &roots)
                .unwrap()
                .command
                .contains("trust_level")
        );
        assert!(
            Pi.launch(&binding, Path::new("/work/a'b"), shell, &roots)
                .unwrap()
                .command
                .contains("--session-dir")
        );
        let grok = Grok
            .launch(&binding, Path::new("/work/a'b"), shell, &roots)
            .unwrap()
            .command;
        assert!(grok.contains("--effort"));
        assert!(grok.contains("--always-approve"));
        assert!(grok.contains("--fullscreen"));
        assert!(!grok.contains("trust_level"));
        assert!(!grok.contains("--session-dir"));
        let bare = Grok
            .launch(
                &SeatBinding {
                    effort: "low".into(),
                    ..SeatBinding::default()
                },
                Path::new("/work"),
                shell,
                &roots,
            )
            .unwrap()
            .command;
        assert!(!bare.contains("--model"));
        assert!(bare.contains("grok"));
        let agy = Antigravity
            .launch(
                &SeatBinding {
                    model: "gemini-4-hydrogen".into(),
                    effort: "xhigh".into(),
                },
                Path::new("/work"),
                shell,
                &roots,
            )
            .unwrap()
            .argv;
        assert_eq!(
            agy,
            [
                "agy",
                "--model",
                "gemini-4-hydrogen",
                "--effort",
                "xhigh",
                "--dangerously-skip-permissions"
            ]
        );
    }
}

#[test]
fn a_seat_starts_through_the_launchers_wrapper_or_plain() {
    for (shell, start) in [
        (Shell::Posix, "exec 'switch' 'auto' '--' 'agy' '--effort'"),
        (Shell::PowerShell, "& 'switch' 'auto' '--' 'agy' '--effort'"),
    ] {
        let plain = Antigravity
            .launch(
                &SeatBinding::default(),
                Path::new("/work"),
                shell,
                &TranscriptRoots::default(),
            )
            .unwrap();
        assert_eq!(plain.program(), "agy");
        assert_eq!(plain.clone().through(vec![], shell), plain);
        let words = ["switch", "auto", "--"].map(str::to_owned).to_vec();
        let wrapped = plain.clone().through(words.clone(), shell);
        assert_eq!(wrapped.argv, [words, plain.argv].concat());
        assert!(wrapped.command.starts_with(start), "{}", wrapped.command);
    }
}

#[test]
fn real_native_sessions_match_archon_readers() {
    let prompt = "Reply exactly: <<<AHJO-DONE run-id=run_parity status=ok artifact=none>>>";
    let cases: [(&dyn HarnessAdapter, &str, TokenUsage); 3] = [
        (
            &Claude,
            "claude",
            TokenUsage {
                input: 2,
                cache_write: 2142,
                cache_read: 649,
                output: 34,
            },
        ),
        (
            &Codex,
            "codex",
            TokenUsage {
                input: 2455,
                cache_write: 0,
                cache_read: 12288,
                output: 22,
            },
        ),
        (
            &Pi,
            "pi",
            TokenUsage {
                input: 4,
                cache_write: 647,
                cache_read: 0,
                output: 34,
            },
        ),
    ];
    for (adapter, name, expected) in cases {
        let p = Pointer {
            text: prompt.into(),
            cwd: "/work".into(),
            transcript: Some(fixture(&format!("real/{name}.jsonl"))),
            binding: Some(match name {
                "codex" => SeatBinding {
                    model: "gpt-6.1-sol".into(),
                    effort: "low".into(),
                },
                "claude" => SeatBinding {
                    model: "opus".into(),
                    effort: "medium".into(),
                },
                _ => SeatBinding {
                    model: "anthropic/opus".into(),
                    effort: "medium".into(),
                },
            }),
            ..Pointer::default()
        };
        let turn = adapter
            .turn(&TranscriptRoots::default(), &p, "run_parity")
            .unwrap();
        assert_eq!(
            turn.state,
            TurnState::Completed {
                text: "<<<AHJO-DONE run-id=run_parity status=ok artifact=none>>>".into()
            },
            "{name}"
        );
        assert_eq!(adapter.tokens_since(&p).unwrap(), expected, "{name}");
    }
}

#[test]
fn completed_turn_must_match_the_selected_model_and_effort() {
    let mut p = Pointer {
        text: "Reply exactly: <<<AHJO-DONE run-id=run_parity status=ok artifact=none>>>".into(),
        cwd: "/work".into(),
        transcript: Some(fixture("real/codex.jsonl")),
        binding: Some(SeatBinding {
            model: "gpt-6.1-sol".into(),
            effort: "low".into(),
        }),
        ..Pointer::default()
    };
    assert!(matches!(
        Codex
            .turn(&TranscriptRoots::default(), &p, "run_parity")
            .unwrap()
            .state,
        TurnState::Completed { .. }
    ));
    p.binding.as_mut().unwrap().effort = "high".into();
    assert!(
        Codex
            .turn(&TranscriptRoots::default(), &p, "run_parity")
            .is_err()
    );
}

#[test]
fn growing_transcripts_never_complete_before_the_native_end() {
    let scratch = std::env::temp_dir().join(format!("ahjo-104-growing-{}", std::process::id()));
    fs::create_dir_all(&scratch).unwrap();
    for (adapter, id) in [
        (&Claude as &dyn HarnessAdapter, "claude"),
        (&Codex as &dyn HarnessAdapter, "codex"),
    ] {
        let fixture = fs::read_to_string(fixture(&format!(
            "seats/{id}-user-chat-then-sentinel.jsonl"
        )))
        .unwrap();
        let path = scratch.join(format!("{id}.jsonl"));
        let p = pointer("chat", path.clone());
        let mut written = String::new();
        let mut completed_at = None;
        for (i, line) in fixture.lines().enumerate() {
            written.push_str(line);
            written.push('\n');
            fs::write(&path, &written).unwrap();
            let turn = adapter
                .turn(&TranscriptRoots::default(), &p, "run_fixture")
                .unwrap();
            if matches!(turn.state, TurnState::Completed { .. }) {
                completed_at = Some(i);
                break;
            }
        }
        let completion = completed_at.expect("eventually completed");
        let line = fixture.lines().nth(completion).unwrap();
        if id == "claude" {
            assert!(line.contains("<<<AHJO-DONE"));
        } else {
            assert!(line.contains("task_complete"));
        }
    }
    fs::remove_dir_all(scratch).unwrap();
}

#[test]
fn claude_reports_background_work_until_native_notice() {
    let scratch = std::env::temp_dir().join(format!("ahjo-104-background-{}", std::process::id()));
    fs::create_dir_all(&scratch).unwrap();
    let path = scratch.join("turn.jsonl");
    let source = fs::read_to_string(fixture("seats/claude-background-then-user.jsonl")).unwrap();
    let prefix = source.lines().take(8).collect::<Vec<_>>().join("\n");
    fs::write(&path, &prefix).unwrap();
    let p = pointer("midturn", path.clone());
    assert_eq!(
        Claude
            .turn(&TranscriptRoots::default(), &p, "run_fixture")
            .unwrap()
            .state,
        TurnState::BackgroundWork
    );
    let notice = r#"{"type":"user","sessionId":"claude-fixture-midturn-session","message":{"content":"<task-notification><tool-use-id>toolu_fixture_3</tool-use-id><status>completed</status></task-notification>"},"isMeta":true}"#;
    // Preserve the fixture's actual session identity on the native notification.
    let first: serde_json::Value = serde_json::from_str(source.lines().next().unwrap()).unwrap();
    let notice = notice.replace(
        "claude-fixture-midturn-session",
        first["sessionId"].as_str().unwrap(),
    );
    fs::write(&path, format!("{prefix}\n{notice}\n")).unwrap();
    assert_eq!(
        Claude
            .turn(&TranscriptRoots::default(), &p, "run_fixture")
            .unwrap()
            .state,
        TurnState::EndedWithoutSentinel
    );
    fs::remove_dir_all(scratch).unwrap();
}

#[test]
fn claude_only_consumes_a_users_pointer_in_the_dispatch_cwd() {
    let scratch = std::env::temp_dir().join(format!("ahjo-104-pointer-{}", std::process::id()));
    fs::create_dir_all(&scratch).unwrap();
    let path = scratch.join("turn.jsonl");
    let pointer_text = "brief";
    let p = Pointer {
        text: pointer_text.into(),
        cwd: "/work".into(),
        transcript: Some(path.clone()),
        binding: Some(SeatBinding {
            model: "opus".into(),
            effort: "medium".into(),
        }),
        ..Pointer::default()
    };
    let wrapped = format!(
        "\n\n<pasted_content id=\"57da\">\n{pointer_text}\n</pasted_content id=\"57da\">\n"
    );
    for (content, cwd, session, origin, meta, want) in [
        (pointer_text, "/work", "session", "human", false, true),
        (wrapped.as_str(), "/work", "session", "human", false, true),
        ("brief plus more", "/work", "session", "human", false, false),
        (
            wrapped.as_str(),
            "/elsewhere",
            "session",
            "human",
            false,
            false,
        ),
        (wrapped.as_str(), "/work", "", "human", false, false),
        (wrapped.as_str(), "/work", "session", "task", false, false),
        (wrapped.as_str(), "/work", "session", "human", true, false),
    ] {
        let user = serde_json::json!({"type":"user","cwd":cwd,"sessionId":session,"origin":{"kind":origin},"isMeta":meta,"message":{"content":content}});
        let answer = serde_json::json!({"type":"assistant","cwd":"/work","sessionId":"session","message":{"model":"claude-opus-5","stop_reason":"end_turn","content":[{"type":"text","text":"<<<AHJO-DONE run-id=run_1 status=ok>>>"}]}});
        fs::write(&path, format!("{user}\n{answer}\n")).unwrap();
        let result = Claude
            .turn(&TranscriptRoots::default(), &p, "run_1")
            .unwrap();
        assert_eq!(
            result.consumed, want,
            "{content:?} {cwd} {session} {origin} {meta}"
        );
        assert_eq!(matches!(result.state, TurnState::Completed { .. }), want);
    }
    fs::remove_dir_all(scratch).unwrap();
}

/// A later turn on a seat whose agent has changed folder: Claude writes the
/// folder its shell stands in on every row, so the correction, the
/// continuation after a resume and the next attempt's brief are recorded in
/// another folder than the seat's (ahjo-8045).
#[test]
fn claude_consumes_a_later_pointer_after_the_agent_changed_folder() {
    let scratch = std::env::temp_dir().join(format!("ahjo-8045-moved-{}", std::process::id()));
    fs::create_dir_all(&scratch).unwrap();
    let path = scratch.join("turn.jsonl");
    let row = |kind: &str, cwd: &str, content: &str| {
        let mut row = serde_json::json!({"type":kind,"cwd":cwd,"sessionId":"session","message":{"model":"claude-opus-5","content":content}});
        if kind == "user" {
            row["origin"] = serde_json::json!({"kind":"human"});
        } else {
            row["message"]["stop_reason"] = "end_turn".into();
        }
        row.to_string()
    };
    let done = "<<<AHJO-DONE run-id=run_1 status=ok>>>";
    let p = |text: &str| Pointer {
        text: text.into(),
        cwd: "/work".into(),
        transcript: Some(path.clone()),
        binding: Some(SeatBinding {
            model: "opus".into(),
            effort: "medium".into(),
        }),
        ..Pointer::default()
    };
    let turn = |pointer: &Pointer| {
        Claude
            .turn(&TranscriptRoots::default(), pointer, "run_1")
            .unwrap()
    };
    fs::write(
        &path,
        [
            row("user", "/work", "first brief"),
            row("assistant", "/work/place", &format!("first {done}")),
            row("user", "/work/place", "second brief"),
            row("assistant", "/work/place", &format!("second {done}")),
        ]
        .join("\n"),
    )
    .unwrap();
    assert_eq!(
        turn(&p("second brief")).state,
        TurnState::Completed {
            text: format!("second {done}")
        }
    );
    assert_eq!(
        turn(&p("first brief")).state,
        TurnState::Completed {
            text: format!("first {done}")
        }
    );
    // A conversation started in another folder is still not the seat's.
    let mut elsewhere = p("second brief");
    elsewhere.cwd = "/other".into();
    assert!(!turn(&elsewhere).consumed);
    fs::remove_dir_all(scratch).unwrap();
}

#[test]
fn claude_detects_replaced_conversation_and_pi_reports_unknown() {
    let scratch =
        std::env::temp_dir().join(format!("ahjo-104-conversation-{}", std::process::id()));
    let sessions = scratch.join("sessions");
    fs::create_dir_all(&sessions).unwrap();
    let roots = TranscriptRoots {
        claude: scratch.join("projects"),
        ..TranscriptRoots::default()
    };
    let p = Pointer {
        pid: Some(4242),
        session_id: Some("old".into()),
        ..Pointer::default()
    };
    assert_eq!(Claude.conversation_replaced(&roots, &p).unwrap(), None);
    fs::write(sessions.join("4242.json"), r#"{"sessionId":"old"}"#).unwrap();
    assert_eq!(
        Claude.conversation_replaced(&roots, &p).unwrap(),
        Some(false)
    );
    fs::write(sessions.join("4242.json"), r#"{"sessionId":"new"}"#).unwrap();
    assert_eq!(
        Claude.conversation_replaced(&roots, &p).unwrap(),
        Some(true)
    );
    assert_eq!(Pi.conversation_replaced(&roots, &p).unwrap(), None);
    fs::remove_dir_all(scratch).unwrap();
}

#[test]
fn transcript_discovery_skips_files_older_than_the_dispatch() {
    use std::time::{Duration, SystemTime};
    let mut nonce = [0u8; 8];
    getrandom::fill(&mut nonce).unwrap();
    let dir = std::env::temp_dir().join(format!(
        "ahjo-105-transcripts-{}",
        u64::from_ne_bytes(nonce)
    ));
    fs::create_dir_all(&dir).unwrap();
    let stale = dir.join("old.jsonl");
    fs::write(&stale, "not a transcript\n").unwrap();
    fs::File::options()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_times(
            std::fs::FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(3600)),
        )
        .unwrap();
    // Written, not copied: a copy on Windows keeps the fixture's older time.
    fs::write(
        dir.join("new.jsonl"),
        fs::read(fixture("real/codex.jsonl")).unwrap(),
    )
    .unwrap();
    let pointer = Pointer {
        text: "Reply exactly: <<<AHJO-DONE run-id=run_parity status=ok artifact=none>>>".into(),
        cwd: "/work".into(),
        not_before: Some(SystemTime::now() - Duration::from_secs(10)),
        binding: Some(SeatBinding {
            model: "gpt-6.1-sol".into(),
            effort: "low".into(),
        }),
        ..Default::default()
    };
    let roots = TranscriptRoots {
        codex: dir.clone(),
        ..Default::default()
    };
    assert!(matches!(
        Codex.turn(&roots, &pointer, "run_parity").unwrap().state,
        TurnState::Completed { .. }
    ));
    fs::remove_dir_all(dir).unwrap();
}

/// Freehand's sessions folder with the recorded session in it, its journal
/// cut to the first `rows` rows, and its `meta.json` saying `status`
/// (`idle` as recorded, `running` as Freehand writes it during a turn).
fn freehand_root(name: &str, rows: usize, status: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("ahjo-d7we-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let dir = root.join("20261210-103532-235ca9");
    fs::create_dir_all(dir.join("log")).unwrap();
    fs::create_dir_all(dir.join(".state")).unwrap();
    for file in ["session.json", "config.json"] {
        fs::copy(fixture(&format!("real/freehand/{file}")), dir.join(file)).unwrap();
    }
    let recorded = fs::read_to_string(fixture("real/freehand/journal.jsonl")).unwrap();
    let text: String = recorded
        .lines()
        .take(rows)
        .map(|row| format!("{row}\n"))
        .collect();
    let path = dir.join("log/journal.jsonl");
    fs::write(&path, text).unwrap();
    // The recorded session's own meta.json, with the status asked for.
    let mut meta: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fixture("real/freehand/meta.json")).unwrap())
            .unwrap();
    meta["status"] = status.into();
    fs::write(dir.join(".state/meta.json"), meta.to_string()).unwrap();
    (root, path)
}

fn freehand_pointer() -> Pointer {
    Pointer {
        text: ANTIGRAVITY_BRIEF.into(),
        cwd: "/work".into(),
        binding: Some(SeatBinding {
            model: "gpt-6-luna".into(),
            effort: "low".into(),
        }),
        ..Pointer::default()
    }
}

#[test]
fn freehand_turn_ends_at_a_reply_without_commands_once_the_session_is_idle() {
    let (root, path) = freehand_root("turn", 7, "idle");
    let roots = TranscriptRoots {
        freehand: root.clone(),
        ..TranscriptRoots::default()
    };
    let pointer = freehand_pointer();
    let turn = Freehand.turn(&roots, &pointer, "run_d7we").unwrap();
    assert!(turn.consumed);
    assert_eq!(turn.session_id, "20261210-103532-235ca9");
    assert_eq!(
        (turn.model.as_str(), turn.effort.as_str()),
        ("gpt-6-luna", "low")
    );
    assert_eq!(turn.transcript.as_deref(), Some(path.as_path()));
    let TurnState::Completed { text } = &turn.state else {
        panic!("not completed: {:?}", turn.state);
    };
    assert!(text.ends_with("<<<AHJO-DONE run-id=run_d7we status=ok>>>"));
    assert_eq!(
        Freehand.turn(&roots, &pointer, "run_other").unwrap().state,
        TurnState::EndedWithoutSentinel
    );
    // The two model responses after the brief; their input counts the cache.
    let pinned = Pointer {
        transcript: Some(path),
        ..pointer.clone()
    };
    let usage = Freehand.tokens_since(&pinned).unwrap();
    assert_eq!((usage.cache_read, usage.cache_write), (1152, 0));
    assert_eq!(usage.input, 1297 + 1441 - 1152);
    // A seat set to another effort did not run this turn.
    let high = Pointer {
        binding: Some(SeatBinding {
            model: "gpt-6-luna".into(),
            effort: "high".into(),
        }),
        ..pointer.clone()
    };
    assert!(Freehand.turn(&roots, &high, "run_d7we").is_err());
    // A session of another folder is not read.
    let elsewhere = Pointer {
        cwd: "/elsewhere".into(),
        ..pointer
    };
    assert!(
        !Freehand
            .turn(&roots, &elsewhere, "run_d7we")
            .unwrap()
            .consumed
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn freehand_turn_waits_through_commands_and_a_running_session() {
    let pointer = freehand_pointer();
    // The reply before the command, the command not yet answered.
    let (root, _) = freehand_root("midturn", 4, "running");
    let roots = TranscriptRoots {
        freehand: root.clone(),
        ..TranscriptRoots::default()
    };
    let turn = Freehand.turn(&roots, &pointer, "run_d7we").unwrap();
    assert!(turn.consumed);
    assert_eq!(turn.state, TurnState::Pending);
    fs::remove_dir_all(root).unwrap();
    // The last reply is written, but the session still runs: a command may follow.
    let (root, _) = freehand_root("running", 7, "running");
    let roots = TranscriptRoots {
        freehand: root.clone(),
        ..TranscriptRoots::default()
    };
    assert_eq!(
        Freehand.turn(&roots, &pointer, "run_d7we").unwrap().state,
        TurnState::Pending
    );
    fs::remove_dir_all(root).unwrap();
    // `/model` during the turn shows in the next response.
    let (root, path) = freehand_root("switched", 7, "running");
    let mut text = fs::read_to_string(&path).unwrap();
    text.push_str(
        r#"{"ts": 1796891760.0, "turn": 3, "kind": "model_call", "model": "gpt-6-astra", "request_model": "gpt-6-astra", "input_tokens": 10, "cached_tokens": 0, "cache_write_tokens": 0, "output_tokens": 1}"#,
    );
    text.push('\n');
    // A queued message keeps the turn going.
    let lines: Vec<&str> = text.lines().collect();
    let mut queued = lines[..4].join("\n");
    queued.push_str(
        "\n{\"ts\": 1796891745.0, \"turn\": 1, \"kind\": \"user\", \"text\": \"also\", \"queued\": true}\n",
    );
    queued.push_str(&lines[4..].join("\n"));
    queued.push('\n');
    fs::write(&path, &queued).unwrap();
    let roots = TranscriptRoots {
        freehand: root.clone(),
        ..TranscriptRoots::default()
    };
    assert!(Freehand.turn(&roots, &pointer, "run_d7we").is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn freehand_trusts_the_seat_folder_with_yes_chosen() {
    let rows = [
        " Do you trust the files in this folder?",
        " /work",
        "",
        " ❯ Yes, I trust this folder  its AGENTS.md and project skills are loaded",
        "   No                      its AGENTS.md and project skills are left out",
        "",
        " ↑↓ move · enter select · esc cancel",
    ];
    assert_eq!(
        Freehand
            .trust_dialog(&plain_screen(&rows))
            .map(|k| k.0)
            .as_deref(),
        Some("Enter")
    );
}

/// Claude Code writes a spent quota as an API error row, and goes on in the
/// same conversation once it is back.
#[test]
fn a_spent_quota_is_read_until_the_conversation_goes_on() {
    let temp = std::env::temp_dir().join(format!("ahjo-quota-rows-{}", std::process::id()));
    fs::create_dir_all(&temp).unwrap();
    let back = time::OffsetDateTime::from_unix_timestamp(1_796_130_000).unwrap();
    let said = time::OffsetDateTime::from_unix_timestamp(1_796_119_200).unwrap();
    let said_at = said
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap();
    let row = |body: serde_json::Value| {
        let mut row =
            serde_json::json!({"cwd":"/work","sessionId":"claude-quota","timestamp":said_at});
        row.as_object_mut()
            .unwrap()
            .extend(body.as_object().unwrap().clone());
        format!("{row}\n")
    };
    let read = |adapter: &dyn HarnessAdapter, name: &str, rows: &[&String]| {
        let path = temp.join(format!("{name}.jsonl"));
        fs::write(
            &path,
            rows.iter().map(|row| row.as_str()).collect::<String>(),
        )
        .unwrap();
        let turn = adapter.turn(
            &TranscriptRoots::default(),
            &pointer("quota", path),
            "run_fixture",
        );
        turn.unwrap().state
    };
    let brief = pointer("quota", PathBuf::new()).text;
    let spent = |until| TurnState::QuotaSpent {
        until,
        said_at: Some(said),
    };

    let asked = row(serde_json::json!({"type":"user","message":{"role":"user","content":brief}}));
    let limits = serde_json::json!({"status":"rejected","resetsAt":back.unix_timestamp(),"rateLimitType":"five_hour"});
    let limited = row(
        serde_json::json!({"type":"assistant","isSidechain":false,"isApiErrorMessage":true,"apiError":"usage_limit_reached","error":"rate_limit","apiErrorStatus":429,"quotaLimits":limits,"message":{"id":"msg_1","model":"<synthetic>","role":"assistant","stop_reason":"stop_sequence","content":[{"type":"text","text":"Your limit is reached"}]}}),
    );
    let told =
        row(serde_json::json!({"type":"system","subtype":"informational","content":"limit"}));
    let goes_on = row(
        serde_json::json!({"type":"user","isMeta":true,"origin":{"kind":"auto-continuation"},"promptSource":"system","message":{"role":"user","content":"Continue"}}),
    );
    let works = row(
        serde_json::json!({"type":"assistant","message":{"id":"msg_2","model":"claude-opus-9","role":"assistant","stop_reason":"tool_use","content":[{"type":"tool_use","id":"tool_1","name":"Bash","input":{}}]}}),
    );
    assert_eq!(
        read(&Claude, "claude", &[&asked, &limited, &told]),
        spent(Some(back))
    );
    for after in [&goes_on, &works] {
        assert_eq!(
            read(&Claude, "claude", &[&asked, &limited, &told, after]),
            TurnState::Pending
        );
    }

    let codex = |kind: &str, payload: serde_json::Value| {
        row(serde_json::json!({"type":kind,"payload":payload}))
    };
    let meta = codex(
        "session_meta",
        serde_json::json!({"id":"codex-quota","cwd":"/work"}),
    );
    let context = codex(
        "turn_context",
        serde_json::json!({"turn_id":"turn_1","cwd":"/work","model":"gpt-6-astra","effort":"low"}),
    );
    let asked = codex(
        "response_item",
        serde_json::json!({"type":"message","role":"user","content":[{"type":"input_text","text":brief}]}),
    );
    let limited = codex(
        "event_msg",
        serde_json::json!({"type":"task_complete","turn_id":"turn_1","last_agent_message":null,"error":{"message":"Your limit is reached. Try again later.","codex_error_info":"usage_limit_exceeded"}}),
    );
    let rows = [&meta, &context, &asked, &limited];
    assert_eq!(read(&Codex, "codex-quota", &rows), spent(None));
    let rows = [&meta, &context, &asked, &limited, &context];
    assert_eq!(read(&Codex, "codex-quota", &rows), TurnState::Pending);
    fs::remove_dir_all(temp).unwrap();
}
