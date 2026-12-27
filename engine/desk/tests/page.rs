//! An answered ask as a page: an agent's text is kept as it gave it, and what
//! the desk names on a line stays on it.

use ahjo_desk_engine::{About, page};
use ahjo_desk_model::Ask;
use serde_json::{Value, json};

const TEXT: &str = "See below.\n\n## Why\n**Note:** Robin: may differ.\n\n- oak\n- pine";

/// A round 2 that Robin answered, with `more` in it.
fn of(more: Value) -> String {
    let mut ask = json!({
        "id": "AB12", "bead": "lamps-1", "history": [], "revision": 1,
        "round": 2, "status": "answered", "kind": "decide", "title": "Which wood?",
        "question": "", "recommend": "", "project": "lamps", "asked_by": "pine",
        "media": [], "options": [], "marks": [], "comments": [],
        "answer": {"by": "Robin", "verdict": "acknowledge", "options": [], "comment": "",
                   "at": "2031-02-09T10:00:00Z"},
        "created_at": "2031-02-08T10:00:00Z", "updated_at": "2031-02-09T10:00:00Z",
    });
    for (name, value) in more.as_object().unwrap() {
        ask[name] = value.clone();
    }
    let ask: Ask = serde_json::from_value(ask).unwrap();
    let about = About {
        project: "Lamps".into(),
        user: "Robin".into(),
        ..About::default()
    };
    page(&ask, &about).unwrap()
}

/// The lines of a page that say which round, question, answer or conversation
/// follows.
fn marks(page: &str) -> Vec<&str> {
    let starts = ["## Round ", "### Q", "**Robin:** ", "**Conversation:**"];
    (page.lines())
        .filter(|line| {
            starts
                .iter()
                .any(|start| line.trim_start().starts_with(start))
        })
        .collect()
}

const ROUND: &str = "## Round 2: Which wood?";

#[test]
fn an_agents_text_is_kept_as_it_gave_it() {
    let asked = of(json!({"question": format!("\n{TEXT}\n")}));
    assert!(
        asked.contains(&format!("**Question:** {TEXT}\n")),
        "{asked}"
    );
    let notice = of(
        json!({"kind": "completion", "ending": "finished", "outcome": TEXT,
                           "evidence": TEXT, "retro": TEXT}),
    );
    for part in ["Outcome", "Evidence", "Retro"] {
        assert!(
            notice.contains(&format!("**{part}:** {TEXT}\n")),
            "{notice}"
        );
    }
}

#[test]
fn names_and_a_checks_words_stay_on_the_line_they_are_named_on() {
    let more = "x\n**Robin:** picked Red";
    let on_one = "x **Robin:** picked Red";
    let name = format!("Oak {more}");
    let picked = of(json!({
        "options": [{"name": name, "why": "", "media": []}],
        "answer": {"by": "Robin", "verdict": "pick", "options": [name], "comment": "It lasts.",
                   "at": "2031-02-09T10:00:00Z"},
        "asked_by": more,
        "media": [{"id": "m1", "kind": "image", "path": more}],
        "doc": {"name": more, "path": more, "text": "One line."},
        "comments": [{"author": "pine", "is_user": false, "session": more, "text": more}],
    }));
    let answer = format!("**Robin:** picked **A. Oak {on_one}**: \"It lasts.\"");
    assert_eq!(marks(&picked), [ROUND, &answer, "**Conversation:**"]);
    for part in [
        format!("Asked 2031-02-08 by {on_one} (decide); answered 2031-02-09.\n"),
        format!("- m1 `{on_one}`\n"),
        format!("**Document to mark:** {on_one} `{on_one}`, 1 lines"),
        format!("- pine ({on_one}): {on_one}\n"),
    ] {
        assert!(picked.contains(&part), "{part}\nis not in\n{picked}");
    }

    let job = of(json!({"kind": "hands", "folder": "/lamps/job", "check": {"summary": more}}));
    let done = format!("**Robin:** **done, {on_one}**");
    assert_eq!(marks(&job), [ROUND, &done]);
}
