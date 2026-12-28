//! The page that Desk writes of an answered ask, as Ahjo Brain reads it:
//! the user's answers are the user's, and what an agent asked is the agent's.
#![cfg(unix)]

use std::fs;
use std::path::Path;
use std::process::Command;

use ahjo_brain_engine::{Brain, Places, Whose};
use ahjo_desk_engine::{About, page};
use serde_json::{Value, json};

const ASKED: &str = "shall all of it be in pine";
const ANSWERED: &str = "I want it to outlast my children";

fn git(pages: &Path, args: &[&str]) {
    let done = Command::new("git")
        .arg("-C")
        .arg(pages)
        .args(["-c", "user.name=Robin"])
        .args(["-c", "user.email=robin@example.invalid"])
        .args(args)
        .env("GIT_CONFIG_GLOBAL", pages.join("none"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(done.status.success(), "{done:?}");
}

/// Whose `quote` is, on the page of an ask with `more` in it.
fn whose(more: &Value, quote: &str) -> (Whose, Option<String>) {
    let mut ask = json!({
        "id": "AB12", "bead": "lamps-1", "history": [], "revision": 1,
        "round": 1, "status": "answered", "kind": "decide", "title": "Which wood?",
        "question": "", "recommend": "", "project": "lamps", "asked_by": "pine",
        "media": [], "options": [], "marks": [], "comments": [],
        "answer": {"by": "Robin", "verdict": "accept", "options": [], "comment": ANSWERED,
                   "at": "2031-02-09T10:00:00Z"},
        "created_at": "2031-02-08T10:00:00Z", "updated_at": "2031-02-09T10:00:00Z",
    });
    for (name, value) in more.as_object().unwrap() {
        ask[name] = value.clone();
    }
    let about = About {
        project: "Lamps".into(),
        user: "Robin".into(),
        ..About::default()
    };
    let text = page(&serde_json::from_value(ask).unwrap(), &about).unwrap();

    let home = tempfile::tempdir().unwrap();
    let pages = home.path().join("pages");
    fs::create_dir_all(&pages).unwrap();
    git(&pages, &["init", "-q", "-b", "main"]);
    fs::write(pages.join("ab12.md"), &text).unwrap();
    git(&pages, &["add", "-A"]);
    let message = "desk: Robin's answers, AB12 round 1";
    git(&pages, &["commit", "-q", "-m", message]);
    let brain = Brain::open(&Places {
        pages,
        sources: home.path().join("sources"),
        index: home.path().join("index"),
        model: None,
        policy: String::new(),
    })
    .unwrap();
    assert!(
        brain.quoted("ab12", quote).unwrap().is_ok(),
        "{quote}\n{text}"
    );
    let said = brain.said("ab12", quote, &|_| false, None).unwrap();
    (said.whose, said.name)
}

#[test]
fn what_an_agent_asked_is_the_agents_and_the_answer_is_the_users() {
    let question = json!({"id": "a", "title": "Wood", "question": ASKED, "recommend": "",
                          "options": [], "media": []});
    let grill = json!({"kind": "grill", "questions": [question],
                       "answer": {"by": "Robin", "verdict": "grill", "options": [],
                                  "comment": ANSWERED, "at": "2031-02-09T10:00:00Z"}});
    let notice = json!({"kind": "completion", "ending": "finished", "outcome": ASKED,
                        "evidence": "It stands.", "retro": "None."});
    for more in [json!({"question": ASKED}), notice, grill] {
        assert_eq!(
            whose(&more, ASKED),
            (Whose::Agent, Some("pine".into())),
            "{more}"
        );
        assert_eq!(whose(&more, ANSWERED), (Whose::User, None), "{more}");
    }
}

#[test]
fn what_an_option_or_a_check_is_called_is_not_the_users_answer() {
    let picked = json!({
        "options": [{"name": ASKED, "why": "", "media": []}],
        "answer": {"by": "Robin", "verdict": "pick", "options": [ASKED], "comment": "",
                   "at": "2031-02-09T10:00:00Z"},
    });
    let job = json!({
        "kind": "hands", "folder": "/lamps/job", "check": {"summary": ASKED},
        "answer": {"by": "Robin", "verdict": "acknowledge", "options": [], "comment": "",
                   "at": "2031-02-09T10:00:00Z"},
    });
    for more in [picked, job] {
        assert_ne!(whose(&more, ASKED).0, Whose::User, "{more}");
    }
}
