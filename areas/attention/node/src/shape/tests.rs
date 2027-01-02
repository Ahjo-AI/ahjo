use super::*;
use serde_json::{Value, json};

const NOW: &str = "2026-12-03T12:00:00Z";

fn now() -> Timestamp {
    NOW.parse().unwrap()
}

fn from<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).unwrap()
}

fn session(i: usize, state: &str, harness: &str, report: Value) -> Value {
    json!({
        "id": format!("${i}"), "name": format!("lane-{i:02}-with-a-longer-name"),
        "user": null, "active": state == "working",
        "last_output": now().as_second() as u64 - 30 * i as u64,
        "harness": harness, "state": state,
        "panes": [{"id": i, "cols": 200, "rows": 50,
            "waiting": if state == "needs-input" { json!("Allow Bash: cargo test?") } else { Value::Null }}],
        "report": report,
    })
}

fn run(i: usize, status: &str, updated: &str) -> Value {
    json!({
        "run_id": format!("run_{i:04}abcdef"), "number": i, "status": status,
        "final": !matches!(status, "running" | "blocked"),
        "relay_slug": "review-before-desk", "relay_id": "msn_x", "relay_rev": 3,
        "input_card_id": "inp", "issue": "ahjo-7rsp", "event_count": 9,
        "resume_allowed": false, "block_code": if status == "blocked" { "folder_changed" } else { "" },
        "started_by": "user", "started_at": updated, "updated_at": updated,
        "input_excerpt": "x", "outputs": [], "sessions": [],
    })
}

fn prompt(i: usize, held: &str, last_status: &str, paused: bool) -> Value {
    json!({
        "id": format!("tsk_{i:04}"), "name": format!("nightly check {i}"), "prompt": "Check",
        "targets": [{"session_name": "ops"}],
        "schedule": {"type": "interval", "every_minutes": 60, "timezone": "UTC"},
        "enabled": true, "paused": paused,
        "next_send": format!("2026-12-03T{:02}:00:00Z", 13 + i % 10),
        "last_send": "2026-12-03T11:00:00Z", "last_status": last_status,
        "created_at": "2026-11-01T00:00:00Z", "updated_at": "2026-11-01T00:00:00Z",
        "held": held,
    })
}

fn issues(projects: usize, open: usize) -> Value {
    let projects: Vec<Value> = (0..projects)
        .map(|p| {
            let items: Vec<Value> = (0..open)
                .map(|i| {
                    json!({"id": format!("p{p}-{i}"), "title": format!("Item {i} of project {p}, said at some length"),
                        "status": if i % 7 == 0 { "in_progress" } else { "open" }, "priority": i % 4,
                        "blocked_by": if i % 5 == 0 { json!(["p0-1"]) } else { json!([]) }})
                })
                .collect();
            json!({"project": format!("/srv/project-{p:02}"), "items": items})
        })
        .collect();
    json!({"node": "n", "projects": projects})
}

/// A node as busy as the user's: 35 sessions, 21 projects, a few runs and
/// prompts.
fn busy() -> Read {
    let sessions: Vec<Value> = (0..35)
        .map(|i| match i % 7 {
            0 => session(i, "needs-input", "claude-code", Value::Null),
            1 => session(
                i,
                "idle",
                "openai-codex",
                json!({"kind": "finished", "summary": "Done: pushed the change and CI is green.", "at": now().as_millisecond() as u64 - 60_000, "seen": false}),
            ),
            2 | 3 => session(i, "working", "claude-code", Value::Null),
            4 => session(i, "working", "none", Value::Null),
            _ => session(i, "idle", "none", Value::Null),
        })
        .collect();
    let runs = vec![
        run(1, "running", "2026-12-03T11:50:00Z"),
        run(2, "blocked", "2026-12-03T11:40:00Z"),
        run(3, "blocked", "2026-12-03T10:00:00Z"),
        run(4, "failed", "2026-12-03T09:00:00Z"),
        run(5, "succeeded", "2026-12-03T08:00:00Z"),
        run(6, "failed", "2026-11-20T08:00:00Z"),
    ];
    let prompts: Vec<Value> = (0..8)
        .map(|i| match i {
            0 => prompt(i, "its target alpha is another session now", "", false),
            1 => prompt(i, "", "error", false),
            2 => prompt(i, "", "success", true),
            _ => prompt(i, "", "success", false),
        })
        .collect();
    let asks: Vec<Value> = (0..18)
        .map(|i| {
            json!({"id": format!("AH{i}"), "desk": "Ahjo", "kind": "decide",
                "title": "A question with a title as long as the titles of questions often are",
                "updated_at": "2026-12-03T11:00:00Z"})
        })
        .collect();
    Read {
        sessions: Some(from(json!({"node": "n", "sessions": sessions}))),
        runs: Some(from(json!({"node": "n", "runs": runs}))),
        scheduled: Some(from(json!({"node": "n", "scheduled_prompts": prompts}))),
        issues: Some(from(issues(21, 30))),
        asks: Some(from(json!({"total": 18, "asks": asks}))),
    }
}

#[test]
fn a_run_that_goes_on_by_itself_is_not_waiting_for_anyone() {
    let mut waits = run(1, "blocked", "2026-12-03T11:50:00Z");
    waits["resume_at"] = json!("2026-12-03T14:00:10Z");
    let read = Read {
        runs: Some(from(json!({"node": "n", "runs": [waits]}))),
        ..Read::default()
    };
    let shown = shape(read, now(), None, &WHOLE);
    assert!(shown.attention.lines.is_empty() && shown.runs.waiting.lines.is_empty());
    assert_eq!(
        shown.runs.running.lines[0].why,
        "waits until 2026-12-03T14:00:10Z, for ahjo-7rsp"
    );
}

fn refs(lines: &Lines) -> Vec<&str> {
    lines.lines.iter().map(|l| l.reference.as_str()).collect()
}

#[test]
fn a_busy_node_fits_in_eight_kilobytes_with_what_was_left_out_counted() {
    let shown = shape(busy(), now(), None, &WHOLE);
    let text = serde_json::to_string(&shown).unwrap();
    assert!(text.len() < 8 * 1024, "{} bytes: {text}", text.len());

    // 5 sessions ask, 5 reports are unseen, 2 runs are blocked, 1 failed today,
    // 1 prompt is held and 1 failed: 15, of which 10 are shown.
    assert_eq!(shown.attention.lines.len(), WHOLE.attention);
    assert_eq!(shown.attention.left_out, 15 - WHOLE.attention);
    // The held prompt has no time and comes first.
    assert_eq!(shown.attention.lines[0].reference, "tsk_0000");
    assert_eq!(
        shown.attention.lines[0].next,
        "ahjo scheduled show tsk_0000"
    );

    assert_eq!(shown.sessions.total, 35);
    assert_eq!(shown.sessions.needs_input, 5);
    assert_eq!(shown.sessions.working, 15);
    // Agents only: shells working are counted but not listed.
    assert_eq!(
        shown.sessions.agents_working.lines.len() + shown.sessions.agents_working.left_out,
        10
    );
    assert_eq!(
        shown.sessions.agents_working.lines[0].next,
        "ahjo session show '$2'"
    );

    assert_eq!(refs(&shown.runs.running), ["run_0001abcdef"]);
    assert_eq!(
        refs(&shown.runs.waiting),
        ["run_0002abcdef", "run_0003abcdef"]
    );
    // The failure of a fortnight ago is not news.
    assert_eq!(
        refs(&shown.runs.ended),
        ["run_0004abcdef", "run_0005abcdef"]
    );
    assert_eq!(
        shown.runs.waiting.lines[1].why,
        "blocked: folder_changed, for ahjo-7rsp"
    );

    assert_eq!(shown.scheduled.paused, 1);
    assert_eq!(shown.scheduled.active.lines.len(), WHOLE.scheduled);
    assert_eq!(shown.scheduled.active.left_out, 1);
    assert_eq!(shown.scheduled.active.lines[0].reference, "tsk_0000");

    assert_eq!(shown.issues.projects.len(), WHOLE.projects);
    assert_eq!(shown.issues.projects_left_out, 1);
    assert_eq!(shown.issues.projects[0].open, 30);
    assert_eq!(shown.issues.projects[0].in_progress, 5);
    assert_eq!(shown.issues.projects[0].blocked, 6);
    assert_eq!(shown.issues.in_progress.lines.len(), WHOLE.in_progress);
    assert_eq!(
        shown.issues.in_progress.left_out,
        21 * 5 - WHOLE.in_progress
    );
}

/// A launch left at a start-up question stays in sight however many agents
/// finish after it (ahjo-8zt8.11).
#[test]
fn an_unanswered_question_is_not_pushed_out_by_newer_reports() {
    let finished = |i: usize| {
        let at = now().as_millisecond() as u64 - i as u64;
        let report = json!({"kind": "finished", "summary": "Done.", "at": at, "seen": false});
        session(i, "idle", "claude-code", report)
    };
    let mut sessions: Vec<Value> = (0..12).map(finished).collect();
    sessions.push(session(500, "needs-input", "claude-code", Value::Null));
    let read = Read {
        sessions: Some(from(json!({"node": "n", "sessions": sessions}))),
        ..Read::default()
    };
    let shown = shape(read, now(), None, &SHORT);
    assert_eq!(refs(&shown.attention)[..2], ["$500", "$0"]);
    assert_eq!(shown.attention.left_out, 3);
}

#[test]
fn since_keeps_only_lines_changed_after_it_and_whole_counts() {
    let since = "2026-12-03T11:30:00Z".parse().unwrap();
    let shown = shape(busy(), now(), Some(since), &WHOLE);
    let attention = refs(&shown.attention);
    // The held prompt has no time and stays, as do the sessions asking
    // and reporting in the last quarter hour and the run blocked since
    // 11:40 (the oldest, left out of ten); the block at 10:00, the failure
    // at 09:00 and the send that failed at 11:00 go.
    assert_eq!(attention[0], "tsk_0000");
    assert_eq!(shown.attention.left_out, 2);
    assert!(!attention.contains(&"run_0003abcdef"), "{attention:?}");
    assert_eq!(refs(&shown.runs.waiting), ["run_0002abcdef"]);
    assert!(!attention.contains(&"tsk_0001"), "{attention:?}");
    assert_eq!(refs(&shown.runs.running), ["run_0001abcdef"]);
    assert!(shown.runs.ended.lines.is_empty());
    assert_eq!(shown.sessions.total, 35);
    assert_eq!(shown.issues.projects.len(), WHOLE.projects);
}

#[test]
fn a_part_not_read_is_empty_not_invented() {
    let shown = shape(Read::default(), now(), None, &WHOLE);
    assert_eq!(shown.sessions.total, 0);
    assert!(shown.attention.lines.is_empty());
    assert!(shown.issues.projects.is_empty());
}

#[test]
fn text_is_one_line_cut_short_and_words_are_quoted_for_a_shell() {
    assert_eq!(cut("a\n  b"), "a b");
    assert_eq!(cut(&"x".repeat(200)).chars().count(), TEXT + 1);
    assert_eq!(shell_word("ahjo-7rsp"), "ahjo-7rsp");
    assert_eq!(shell_word("o/n#3"), "o/n#3");
    assert_eq!(shell_word("$3"), "'$3'");
    assert_eq!(shell_word("it's"), r"'it'\''s'");
}

/// A chat reads what needs attention, a few lines of the rest, and which
/// argument gives more (ahjo-k1dq.14).
#[test]
fn a_summary_keeps_what_needs_attention_and_says_what_it_left_out() {
    let whole = shape(busy(), now(), None, &WHOLE);
    let mut short = shape(busy(), now(), None, &Most::new(true, None));
    shorten(&mut short);
    let size = serde_json::to_string(&short).unwrap().len();
    println!("a chat's summary of a busy node, its runs too: {size} bytes");
    assert!(size < 5 * 1024, "{size} bytes");
    assert_eq!(refs(&short.attention), refs(&whole.attention));
    assert!(short.attention.lines.iter().all(|l| !l.next.is_empty()));
    assert_eq!(short.issues.in_progress.lines.len(), 4);
    assert_eq!(short.issues.in_progress.left_out, 21 * 5 - 4);
    assert!(short.issues.in_progress.lines[0].next.is_empty());
    assert_eq!(short.sessions.total, whole.sessions.total);
    let said = short.shortened.unwrap();
    assert!(said.contains("more lines: limit"), "{said}");
    assert!(said.contains("next outside attention: full"), "{said}");
    // 105 are in progress, and a limit gives 100.
    assert!(
        said.contains("to 100, and all of them issue_list"),
        "{said}"
    );

    let more = shape(busy(), now(), None, &Most::new(true, Some(50)));
    assert_eq!(more.issues.in_progress.lines.len(), 50);
    assert_eq!(more.attention.left_out, 0);
}

/// What waits on the Desk is told apart from what needs attention, questions
/// before notices, and what a list did not reach is counted (ahjo-38ri0).
#[test]
fn open_asks_are_told_questions_first() {
    let ask = |id: &str, kind: &str, at: &str| {
        json!({ "id": id, "desk": "Lamps", "kind": kind, "status": "open",
                "title": format!("About {id}"), "updated_at": at })
    };
    let waiting = json!({ "total": 7, "asks": [
        ask("L9", "completion", "2026-12-03T11:59:00.200+00:00"),
        ask("L8", "decide", "2026-12-03T11:50:00+00:00"),
        ask("L2", "grill", "2026-12-01T10:00:00+00:00"),
    ] });
    let read = || Read {
        asks: Some(from(waiting.clone())),
        ..Read::default()
    };
    let shown = shape(read(), now(), None, &WHOLE);
    let asks = shown.asks.unwrap();
    assert_eq!(refs(&asks), ["L8", "L2", "L9"]);
    assert_eq!(asks.left_out, 4);
    assert_eq!(asks.lines[0].why, "decide, on the desk Lamps");
    assert_eq!(asks.lines[0].next, "desk show L8");
    assert!(shown.attention.lines.is_empty());

    let since = "2026-12-03T11:30:00Z".parse().unwrap();
    let shown = shape(read(), now(), Some(since), &WHOLE);
    assert_eq!(refs(&shown.asks.unwrap()), ["L8", "L9"]);
    // No Desk is not an empty one.
    assert!(shape(Read::default(), now(), None, &WHOLE).asks.is_none());
}
