//! Maintaining Beads through the issue commands alone: partial edits,
//! ownership, links, comments and bounded reads, against a fake bd that keeps its
//! store as files the tests read directly.
#![cfg(unix)]
use ahjo_node_kit::{Built, Listing, Setup};
use ahjo_testkit::node::Node;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

static BD: OnceLock<String> = OnceLock::new();
fn build(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_issue::build_with(
        setup,
        ahjo_issue::Bd::new(BD.get().unwrap()).waited_for(Duration::from_secs(30)),
        ahjo_issue::Gh::new("/nonexistent/gh-must-not-run"),
    )
}
const ISSUE: Listing = Listing {
    build: &build,
    ..ahjo_issue::LISTING
};

/// A node reading one fake store with the prefix `prefix`, holding
/// `count` open Beads, and the store's folder.
async fn start(label: &str, prefix: &str, count: usize) -> (Node, PathBuf) {
    start_as(ISSUE, label, prefix, count).await
}

async fn start_as(area: Listing, label: &str, prefix: &str, count: usize) -> (Node, PathBuf) {
    let dir = ahjo_testkit::fresh_dir(label);
    BD.get_or_init(|| {
        let program = ahjo_testkit::fresh_dir("fake-bd").join("bd");
        ahjo_testkit::tmux::write_script(&program, include_str!("fixtures/work/fake-bd.sh"));
        program.display().to_string()
    });
    ahjo_testkit::beads::store(&dir, prefix);
    let config = format!(
        "[issue]\nprojects = [\"beads {}\"]\nrepositories = [\"github o/r\"]\n",
        dir.display()
    );
    let node = Node::start(&[area], &config).await.unwrap();
    for n in 1..=count {
        node.call(
            "issue_create",
            json!({"project": dir.display().to_string(), "title": format!("T{n}"), "description": format!("D{n}"), "type": "task"}),
        )
        .await
        .unwrap();
    }
    (node, dir)
}

fn stored(dir: &Path, id: &str, field: &str) -> String {
    std::fs::read_to_string(dir.join(".beads").join(id).join(field)).unwrap_or_default()
}

/// The fake's calls since the last look, each its arguments.
fn calls(dir: &Path) -> Vec<String> {
    let file = dir.join(".beads/calls");
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    std::fs::write(&file, "").unwrap();
    text.lines().map(str::to_owned).collect()
}

fn writes(dir: &Path) -> Vec<String> {
    calls(dir)
        .into_iter()
        .filter(|c| {
            !c.starts_with("list")
                && !c.starts_with("config")
                && !c.starts_with("dep list")
                && (!c.starts_with("comments ") || c.starts_with("comments add"))
        })
        .collect()
}

async fn code(node: &Node, command: &str, args: Value) -> String {
    node.call(command, args).await.unwrap_err().code
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_changes_only_the_fields_it_names() {
    let (node, dir) = start("issue-edit", "ed", 2).await;
    let shown = node
        .call(
            "issue_edit",
            json!({"ref": "ed-1", "priority": 1, "assignee": "kim", "add_labels": ["a", "b"]}),
        )
        .await
        .unwrap();
    assert_eq!(shown["item"]["priority"], 1, "{shown}");
    calls(&dir);
    let shown = node
        .call("issue_edit", json!({"ref": "ed-1", "title": "New title"}))
        .await
        .unwrap();
    assert_eq!(writes(&dir), ["update ed-1 --title=New title"]);
    assert_eq!(stored(&dir, "ed-1", "title"), "New title");
    assert_eq!(stored(&dir, "ed-1", "description"), "D1");
    assert_eq!(stored(&dir, "ed-1", "priority"), "1");
    assert_eq!(stored(&dir, "ed-1", "assignee"), "kim");
    assert_eq!(stored(&dir, "ed-1", "labels"), "a\nb\n");
    let item = &shown["item"];
    assert_eq!(item["title"], "New title");
    assert_eq!(item["assignees"], json!(["kim"]));
    assert!(shown["line"].as_str().unwrap().contains("New title"));

    // The description replaced, a label taken off, the assignee cleared.
    node.call(
        "issue_edit",
        json!({"ref": "ed-1", "description": "Rewritten", "remove_labels": ["a"], "assignee": ""}),
    )
    .await
    .unwrap();
    assert_eq!(stored(&dir, "ed-1", "description"), "Rewritten");
    assert_eq!(stored(&dir, "ed-1", "labels"), "b\n");
    assert_eq!(stored(&dir, "ed-1", "assignee"), "");
    assert_eq!(stored(&dir, "ed-1", "title"), "New title");

    // Closing goes through bd close with its reason; another status after
    // closed reopens first.
    calls(&dir);
    let closed = node
        .call(
            "issue_edit",
            json!({"ref": "ed-1", "status": "closed", "reason": "Done in 1a2b"}),
        )
        .await
        .unwrap();
    assert_eq!(writes(&dir), ["close ed-1 --reason=Done in 1a2b"]);
    assert_eq!(closed["item"]["status"], "closed");
    assert!(
        closed["item"]["body"]
            .as_str()
            .unwrap()
            .contains("Done in 1a2b")
    );
    // Closed already, other words would be kept nowhere: it says so, and a
    // retry with the same ones is answered.
    calls(&dir);
    let close = |reason: &str| json!({"ref": "ed-1", "status": "closed", "reason": reason});
    let refused = node.call("issue_edit", close("Mine")).await.unwrap_err();
    assert_eq!(refused.code, "invalid_value");
    assert!(refused.message.contains("already closed"), "{refused:?}");
    node.call("issue_edit", close("Done in 1a2b"))
        .await
        .unwrap();
    assert!(writes(&dir).is_empty());
    node.call(
        "issue_edit",
        json!({"ref": "ed-1", "status": "in_progress"}),
    )
    .await
    .unwrap();
    assert_eq!(
        writes(&dir),
        ["reopen ed-1", "update ed-1 --status=in_progress"]
    );
    assert_eq!(stored(&dir, "ed-1", "status"), "in_progress");

    // ed-2 was never touched.
    assert_eq!(stored(&dir, "ed-2", "title"), "T2");
    assert_eq!(stored(&dir, "ed-2", "status"), "open");
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

/// A Bead's acceptance criteria, notes and design are fields of their own:
/// a handoff is kept in the notes, and a reviewer reads the acceptance.
#[tokio::test(flavor = "multi_thread")]
async fn a_beads_own_texts_are_written_each_in_its_field() {
    let (node, dir) = start("issue-texts", "tx", 0).await;
    let texts = ["acceptance", "notes", "design"];
    let mut create = json!({
        "project": dir.display().to_string(), "title": "T", "description": "D", "type": "task",
    });
    for field in texts {
        create[field] = json!(format!("--{field}, line 1\n- \"line\" 2"));
    }
    node.call("issue_create", create).await.unwrap();
    assert_eq!(stored(&dir, "tx-1", "description"), "D");
    for field in texts {
        let text = format!("--{field}, line 1\n- \"line\" 2");
        assert_eq!(stored(&dir, "tx-1", field), text);
    }

    // One at a time, so a text that reached another field would show.
    for field in texts {
        let mut edit = json!({"ref": "tx-1"});
        edit[field] = json!(format!("{field} again\nand \"more\""));
        let shown = node.call("issue_edit", edit).await.unwrap();
        let body = shown["item"]["body"].as_str().unwrap();
        assert!(
            body.contains(&format!("{field} again\nand \"more\"")),
            "{body}"
        );
    }
    for field in texts {
        let text = format!("{field} again\nand \"more\"");
        assert_eq!(stored(&dir, "tx-1", field), text);
    }

    calls(&dir);
    node.call("issue_edit", json!({"ref": "tx-1", "acceptance": ""}))
        .await
        .unwrap();
    assert_eq!(writes(&dir), ["update tx-1 --acceptance="]);
    assert_eq!(stored(&dir, "tx-1", "acceptance"), "");

    // A GitHub issue has none of them, and is refused before gh runs.
    for field in texts {
        let mut on_github = json!({"project": "o/r", "title": "T", "description": "D"});
        on_github[field] = json!("x");
        assert_eq!(
            code(&node, "issue_create", on_github).await,
            "not_supported"
        );
        let mut edit = json!({"ref": "o/r#3"});
        edit[field] = json!("x");
        assert_eq!(code(&node, "issue_edit", edit).await, "not_supported");
    }
}

/// A person's edit takes minutes, and an agent may write the same text
/// meanwhile: neither one's words may be lost.
#[tokio::test(flavor = "multi_thread")]
async fn a_text_changed_since_the_edit_started_is_not_written_over() {
    let (node, dir) = start("issue-write", "wr", 1).await;
    let write = |part: &str, text: &str, was: &str| {
        let args = json!({"ref": "wr-1", "part": part, "text": text, "was": was});
        node.call("issue_write", args)
    };
    calls(&dir);
    let answer = write("description", "Mine\n", "D1").await.unwrap();
    assert_eq!(answer, json!({"outcome": "written", "now": "Mine"}));
    assert_eq!(writes(&dir), ["update wr-1 --description=Mine"]);

    // The same write again, its first answer lost, is not a clash.
    let answer = write("description", "Mine", "D1").await.unwrap();
    assert_eq!(answer["outcome"], "written");
    assert!(writes(&dir).is_empty());

    let edit = json!({"ref": "wr-1", "description": "Theirs", "notes": "N"});
    node.call("issue_edit", edit).await.unwrap();
    calls(&dir);
    let answer = write("description", "Mine, longer", "Mine").await.unwrap();
    assert_eq!(answer, json!({"outcome": "changed", "now": "Theirs"}));
    assert!(writes(&dir).is_empty());
    assert_eq!(stored(&dir, "wr-1", "description"), "Theirs");
    // Theirs seen, mine replaces it; another text's change is no clash.
    write("description", "Mine, longer", "Theirs")
        .await
        .unwrap();
    assert_eq!(stored(&dir, "wr-1", "description"), "Mine, longer");
    assert_eq!(stored(&dir, "wr-1", "notes"), "N");

    // A text not written yet starts from nothing; a title stands alone.
    write("design", "## Plan\n\nOne", "").await.unwrap();
    assert_eq!(stored(&dir, "wr-1", "design"), "## Plan\n\nOne");
    write("title", "T1 again", "T1").await.unwrap();
    assert_eq!(stored(&dir, "wr-1", "title"), "T1 again");

    let read = json!({"reference": "wr-1"});
    let read = node.call("issue_read_snapshot", read).await.unwrap();
    assert_eq!(
        read["parts"],
        json!([
            {"part": "description", "text": "Mine, longer"},
            {"part": "design", "text": "## Plan\n\nOne"},
            {"part": "notes", "text": "N"},
        ])
    );

    for (args, expected) in [
        (
            json!({"ref": "wr-1", "part": "title", "text": " ", "was": "T1 again"}),
            "bad_request",
        ),
        (
            json!({"ref": "wr-1", "part": "reason", "text": "x", "was": ""}),
            "not_supported",
        ),
        (
            json!({"ref": "o/r#3", "part": "notes", "text": "x", "was": ""}),
            "not_supported",
        ),
    ] {
        assert_eq!(
            code(&node, "issue_write", args.clone()).await,
            expected,
            "{args}"
        );
    }
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn refusals_name_what_was_wrong() {
    let (node, dir) = start("issue-refusals", "rf", 2).await;
    for (args, expected) in [
        (json!({"ref": "rf-1"}), "bad_request"),
        (json!({"ref": "rf-1", "reason": "x"}), "bad_request"),
        (json!({"ref": "rf-1", "priority": 7}), "invalid_value"),
        (
            json!({"ref": "rf-1", "status": "sideways"}),
            "invalid_value",
        ),
        (
            json!({"ref": "not a reference", "title": "x"}),
            "invalid_reference",
        ),
        (json!({"ref": "zz-1", "title": "x"}), "invalid_reference"),
        (json!({"ref": "rf-404", "title": "x"}), "not_found"),
        (json!({"ref": "o/r#3", "priority": 1}), "not_supported"),
        (
            json!({"ref": "o/r#3", "status": "blocked"}),
            "not_supported",
        ),
    ] {
        assert_eq!(
            code(&node, "issue_edit", args.clone()).await,
            expected,
            "{args}"
        );
    }
    assert_eq!(stored(&dir, "rf-1", "status"), "open", "nothing changed");
    assert_eq!(
        code(&node, "issue_show", json!({"ref": "zz-1"})).await,
        "invalid_reference"
    );
    assert_eq!(
        code(&node, "issue_claim", json!({"ref": "o/r#3"})).await,
        "not_supported"
    );
    // A store that is gone: the project's folder lost its .beads.
    let shown = node
        .call("issue_show", json!({"ref": "rf-1"}))
        .await
        .unwrap();
    let reference = shown["item"]["reference"].as_str().unwrap().to_owned();
    std::fs::rename(dir.join(".beads"), dir.join("beads-away")).unwrap();
    let error = node
        .call("issue_edit", json!({"ref": reference, "title": "x"}))
        .await
        .unwrap_err();
    assert_eq!(error.code, "no_store", "{}", error.message);
    assert!(error.message.contains("bd init"), "{}", error.message);
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn comments_are_added_and_read_back_newest_last() {
    let (node, dir) = start("issue-comment", "cm", 1).await;
    calls(&dir);
    let shown = node
        .call(
            "issue_comment",
            json!({"ref": "cm-1", "text": "Reproduced on flight 12 logs; starting on it.", "author": "agent-a"}),
        )
        .await
        .unwrap();
    assert_eq!(
        writes(&dir),
        ["comments add cm-1 --author=agent-a -- Reproduced on flight 12 logs; starting on it."]
    );
    assert_eq!(
        stored(&dir, "cm-1", "comments/1/text"),
        "Reproduced on flight 12 logs; starting on it."
    );
    assert_eq!(stored(&dir, "cm-1", "comments/1/author"), "agent-a");
    assert_eq!(stored(&dir, "cm-1", "description"), "D1", "left as it was");
    assert_eq!(shown["item"]["id"], "cm-1", "{shown}");
    assert_eq!(
        shown["comments"],
        json!([{"author": "agent-a", "created": "2026-11-02T00:01:00Z",
                "text": "Reproduced on flight 12 logs; starting on it."}])
    );
    assert!(shown.get("earlier_comments").is_none(), "{shown}");

    // Text that starts with a dash is the comment, not a flag; without an
    // author it is the node's user's.
    node.call(
        "issue_comment",
        json!({"ref": "cm-1", "text": "--status=closed"}),
    )
    .await
    .unwrap();
    assert_eq!(stored(&dir, "cm-1", "comments/2/text"), "--status=closed");
    assert_eq!(stored(&dir, "cm-1", "comments/2/author"), "node-user");
    assert_eq!(stored(&dir, "cm-1", "status"), "open");

    // A long thread answers its latest comments, the newest last, and says
    // how many came before.
    for n in 3..=23 {
        node.call(
            "issue_comment",
            json!({"ref": "cm-1", "text": format!("C{n}")}),
        )
        .await
        .unwrap();
    }
    let shown = node
        .call("issue_show", json!({"ref": "cm-1"}))
        .await
        .unwrap();
    let comments = shown["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 20, "{shown}");
    assert_eq!(shown["earlier_comments"], 3);
    assert_eq!(comments[0]["text"], "C4");
    assert_eq!(comments[19]["text"], "C23");
    let all = node
        .call("issue_list_comments", json!({"ref": "cm-1"}))
        .await
        .unwrap();
    let all = all["comments"].as_array().unwrap();
    assert_eq!(all.len(), 23);
    assert_eq!(all[1]["text"], "--status=closed");
    assert_eq!(all[22]["text"], "C23");

    // A summary counts them without a second run of bd, which takes as long
    // as the first (ahjo-k1dq.17), and gives as many as are asked for.
    calls(&dir);
    let short = node
        .call("issue_show", json!({"ref": "cm-1", "full": false}))
        .await
        .unwrap();
    assert_eq!(short["earlier_comments"], 23, "{short}");
    assert!(short.get("comments").is_none(), "{short}");
    let runs = calls(&dir);
    assert!(!runs.iter().any(|c| c.starts_with("comments")), "{runs:?}");
    let two = node
        .call("issue_show", json!({"ref": "cm-1", "limit": 2}))
        .await
        .unwrap();
    assert_eq!(two["comments"][1]["text"], "C23", "{two}");
    assert_eq!(two["earlier_comments"], 21);
    // One added since is counted: the count is as fresh as the comments.
    node.call("issue_comment", json!({"ref": "cm-1", "text": "C24"}))
        .await
        .unwrap();
    let short = node
        .call("issue_show", json!({"ref": "cm-1", "full": false}))
        .await
        .unwrap();
    assert_eq!(short["earlier_comments"], 24, "{short}");
    // A bd that gives no count is said to give none, and its comments are read.
    ahjo_testkit::beads::write(&dir, "no-counts", "");
    let short = node
        .call("issue_show", json!({"ref": "cm-1", "full": false}))
        .await
        .unwrap();
    let said = short["shortened"].as_str().unwrap();
    assert!(said.contains("comments, which bd did not count"), "{said}");
    let whole = node
        .call("issue_show", json!({"ref": "cm-1"}))
        .await
        .unwrap();
    assert_eq!(whole["earlier_comments"], 4, "{whole}");
    std::fs::remove_file(dir.join(".beads/no-counts")).unwrap();
    ahjo_testkit::beads::changed(&dir);

    // Refusals write nothing.
    calls(&dir);
    for (args, expected) in [
        (json!({"ref": "cm-1", "text": "  "}), "bad_request"),
        (
            json!({"ref": "cm-1", "text": "x", "author": ""}),
            "bad_request",
        ),
        (json!({"ref": "cm-404", "text": "x"}), "not_found"),
        (json!({"ref": "zz-1", "text": "x"}), "invalid_reference"),
        (json!({"ref": "o/r#3", "text": "x"}), "not_supported"),
    ] {
        assert_eq!(
            code(&node, "issue_comment", args.clone()).await,
            expected,
            "{args}"
        );
    }
    assert!(writes(&dir).is_empty());
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

/// After a change a chat gets the item in short, with what the change was in
/// it, and is told that issue_show gives the rest: the same call again would
/// make the change again (ahjo-v6a1).
#[tokio::test(flavor = "multi_thread")]
async fn a_change_answers_in_short_with_what_it_changed() {
    let (node, dir) = start("issue-short", "sh", 14).await;
    for n in 2..=13 {
        let link = json!({"ref": format!("sh-{n}"), "to": "sh-1", "type": "parent"});
        node.call("issue_link", link).await.unwrap();
    }
    let edit = json!({"ref": "sh-1", "priority": 0, "notes": "n".repeat(4_000), "full": false});
    let edited = node.call("issue_edit", edit).await.unwrap();
    assert_eq!(edited["edited"], json!(["notes", "priority"]), "{edited}");
    assert_eq!(edited["item"]["priority"], 0);
    let body = edited["item"]["body"].as_str().unwrap();
    assert!(body.contains("[500 of 4000 characters]"), "{body}");
    assert_eq!(edited["family"].as_array().unwrap().len(), 10);
    let said = edited["shortened"].as_str().unwrap();
    assert!(said.starts_with("by issue_show: "), "{said}");
    assert_eq!(stored(&dir, "sh-1", "notes").len(), 4_000);

    // The other end of a new link comes first, though the family is cut.
    let link = json!({"ref": "sh-1", "to": "sh-14", "type": "related", "full": false});
    let linked = node.call("issue_link", link).await.unwrap();
    assert_eq!(linked["family"][0]["id"], "sh-14", "{linked}");
    for text in ["one", "two"] {
        let comment = json!({"ref": "sh-1", "text": text, "full": false});
        let commented = node.call("issue_comment", comment).await.unwrap();
        assert_eq!(commented["comments"][0]["text"], text, "{commented}");
    }
    calls(&dir);
    let claim = json!({"ref": "sh-1", "assignee": "me", "full": false});
    let claimed = node.call("issue_claim", claim).await.unwrap();
    assert_eq!(claimed["item"]["assignees"], json!(["me"]), "{claimed}");
    assert_eq!(claimed["earlier_comments"], 2, "{claimed}");
    let runs = calls(&dir);
    assert!(!runs.iter().any(|c| c.starts_with("comments")), "{runs:?}");
    let release = json!({"ref": "sh-1", "full": false});
    let released = node.call("issue_release", release).await.unwrap();
    assert_eq!(released["item"]["status"], "open", "{released}");
    // Everybody else gets all of it.
    let whole = node.call("issue_release", json!({"ref": "sh-1"})).await;
    let whole = whole.unwrap();
    assert_eq!(whole["family"].as_array().unwrap().len(), 13, "{whole}");
    assert_eq!(whole["comments"].as_array().unwrap().len(), 2);
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

/// A store without a readable Dolt manifest is read once per watch, so a
/// comment's own command has to have it read again (ahjo-l1rq).
#[tokio::test(flavor = "multi_thread")]
async fn a_comment_reaches_the_watchers_of_a_store_without_a_manifest() {
    let (node, dir) = start("issue-comment-watched", "cw", 1).await;
    std::fs::remove_dir_all(dir.join(".beads/embeddeddolt")).unwrap();
    let (mut ws, _) = tokio_tungstenite::connect_async(node.ws()).await.unwrap();
    ws.next().await.unwrap().unwrap();
    let watch = Message::Binary(vec![ahjo_issue_contract::WATCH, 1].into());
    ws.send(watch).await.unwrap();
    let mut counted = async |want: u64| {
        let seen = async {
            loop {
                let data = ws.next().await.unwrap().unwrap().into_data();
                if data.first() == Some(&ahjo_issue_contract::SNAPSHOT) {
                    let said: Value = serde_json::from_slice(&data[1..]).unwrap();
                    let item = &said["projects"][0]["items"][0];
                    if item["id"] == "cw-1" && item["comment_count"].as_u64().unwrap_or(0) == want {
                        return;
                    }
                }
            }
        };
        tokio::time::timeout(ahjo_testkit::timeout(Duration::from_secs(10)), seen)
            .await
            .unwrap_or_else(|_| panic!("no snapshot counted {want} comments"));
    };
    counted(0).await;
    let comment = json!({"ref": "cw-1", "text": "Seen again."});
    node.call("issue_comment", comment).await.unwrap();
    counted(1).await;
    drop(ws);
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claim_is_refused_while_someone_else_holds_it() {
    let (node, dir) = start("issue-claim", "cl", 2).await;
    let claimed = node
        .call("issue_claim", json!({"ref": "cl-1", "assignee": "agent-a"}))
        .await
        .unwrap();
    assert_eq!(claimed["item"]["status"], "in_progress");
    assert_eq!(claimed["item"]["assignees"], json!(["agent-a"]));
    // Claiming again under the same name changes nothing.
    node.call("issue_claim", json!({"ref": "cl-1", "assignee": "agent-a"}))
        .await
        .unwrap();
    let error = node
        .call("issue_claim", json!({"ref": "cl-1", "assignee": "agent-b"}))
        .await
        .unwrap_err();
    assert_eq!(error.code, "claimed");
    assert!(error.message.contains("agent-a"), "{}", error.message);
    assert_eq!(stored(&dir, "cl-1", "assignee"), "agent-a");
    // The list shows who holds what, and finds it by holder.
    let mine = node
        .call("issue_list", json!({"assignee": "agent-a"}))
        .await
        .unwrap();
    let items = &mine["projects"][0]["items"];
    assert_eq!(items.as_array().unwrap().len(), 1, "{mine}");
    assert_eq!(items[0]["assignees"], json!(["agent-a"]));
    let free = node
        .call("issue_list", json!({"assignee": ""}))
        .await
        .unwrap();
    assert_eq!(free["projects"][0]["items"][0]["id"], "cl-2", "{free}");

    let released = node
        .call("issue_release", json!({"ref": "cl-1"}))
        .await
        .unwrap();
    assert_eq!(released["item"]["status"], "open");
    assert_eq!(released["item"]["assignees"], json!([]));
    assert_eq!(stored(&dir, "cl-1", "assignee"), "");
    node.call("issue_claim", json!({"ref": "cl-1"}))
        .await
        .unwrap();
    assert_eq!(stored(&dir, "cl-1", "assignee"), "node-user");

    node.call("issue_edit", json!({"ref": "cl-2", "status": "closed"}))
        .await
        .unwrap();
    assert_eq!(
        code(&node, "issue_claim", json!({"ref": "cl-2"})).await,
        "not_claimable"
    );
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn links_are_made_shown_and_removed() {
    let (node, dir) = start("issue-links", "ln", 4).await;
    let family = |shown: &Value, field: &str| -> Vec<String> {
        match &shown["item"]["family"][field] {
            Value::String(one) => vec![one.clone()],
            Value::Array(all) => all
                .iter()
                .map(|r| r.as_str().unwrap().rsplit('#').next().unwrap().to_owned())
                .collect(),
            _ => vec![],
        }
    };
    let ids = |shown: &Value| -> Vec<String> {
        shown["family"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["id"].as_str().unwrap().to_owned())
            .collect()
    };
    let link = |kind: &'static str, from: &'static str, to: &'static str| {
        let node = &node;
        async move {
            node.call("issue_link", json!({"ref": from, "to": to, "type": kind}))
                .await
                .unwrap()
        }
    };
    let shown = link("blocks", "ln-1", "ln-2").await;
    assert_eq!(family(&shown, "blocking"), ["ln-2"]);
    assert!(ids(&shown).contains(&"ln-2".to_owned()), "{shown}");
    let other = node
        .call("issue_show", json!({"ref": "ln-2"}))
        .await
        .unwrap();
    assert_eq!(family(&other, "blockers"), ["ln-1"]);
    assert_eq!(
        code(
            &node,
            "issue_link",
            json!({"ref": "ln-2", "to": "ln-1", "type": "blocks"})
        )
        .await,
        "cycle"
    );
    assert_eq!(
        code(
            &node,
            "issue_link",
            json!({"ref": "ln-2", "to": "ln-1", "type": "discovered_from"})
        )
        .await,
        "link_conflict"
    );
    let shown = link("parent", "ln-3", "ln-1").await;
    assert_eq!(
        shown["item"]["family"]["parent"]
            .as_str()
            .unwrap()
            .rsplit('#')
            .next(),
        Some("ln-1")
    );
    let shown = link("related", "ln-3", "ln-4").await;
    assert_eq!(family(&shown, "related"), ["ln-4"]);
    let shown = link("discovered_from", "ln-4", "ln-1").await;
    assert_eq!(family(&shown, "discovered_from"), ["ln-1"]);
    // ln-2 replaces ln-4, which bd closes.
    let shown = link("supersedes", "ln-2", "ln-4").await;
    assert_eq!(family(&shown, "supersedes"), ["ln-4"]);
    assert_eq!(stored(&dir, "ln-4", "status"), "closed");
    let old = node
        .call("issue_show", json!({"ref": "ln-4"}))
        .await
        .unwrap();
    assert_eq!(family(&old, "superseded_by"), ["ln-2"]);
    // ln-3 repeats ln-2, and bd closes ln-3.
    let shown = link("duplicates", "ln-3", "ln-2").await;
    assert_eq!(family(&shown, "duplicates"), ["ln-2"]);
    assert_eq!(stored(&dir, "ln-3", "status"), "closed");

    for (kind, from, to, field) in [
        ("blocks", "ln-1", "ln-2", "blocking"),
        ("parent", "ln-3", "ln-1", "parent"),
        ("related", "ln-3", "ln-4", "related"),
        ("discovered_from", "ln-4", "ln-1", "discovered_from"),
        ("supersedes", "ln-2", "ln-4", "supersedes"),
        ("duplicates", "ln-3", "ln-2", "duplicates"),
    ] {
        let args = json!({"ref": from, "to": to, "type": kind});
        let shown = node.call("issue_unlink", args.clone()).await.unwrap();
        assert!(family(&shown, field).is_empty(), "{kind}: {shown}");
        assert_eq!(
            code(&node, "issue_unlink", args).await,
            "not_linked",
            "{kind}"
        );
    }
    let links = std::fs::read_to_string(dir.join(".beads/links")).unwrap();
    assert_eq!(links, "", "every link removed, both ends of related");
    assert_eq!(stored(&dir, "ln-3", "parent"), "");
    // Unlinking leaves closed what a link closed.
    assert_eq!(stored(&dir, "ln-4", "status"), "closed");
    for (args, expected) in [
        (
            json!({"ref": "ln-1", "to": "ln-1", "type": "blocks"}),
            "bad_request",
        ),
        (
            json!({"ref": "ln-1", "to": "o/r#2", "type": "related"}),
            "other_store",
        ),
        (
            json!({"ref": "ln-1", "to": "ln-404", "type": "related"}),
            "not_found",
        ),
    ] {
        assert_eq!(
            code(&node, "issue_link", args.clone()).await,
            expected,
            "{args}"
        );
    }
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn pages_hold_every_item_exactly_once() {
    let (node, dir) = start("issue-pages", "pg", 12).await;
    node.call("issue_edit", json!({"ref": "pg-5", "status": "closed"}))
        .await
        .unwrap();
    let project = dir.display().to_string();
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut args = json!({"project": project, "limit": 5});
        if let Some(cursor) = &cursor {
            args["cursor"] = json!(cursor);
        }
        let page = node.call("issue_list", args).await.unwrap();
        assert_eq!(page["projects"][0]["total"], 11, "{page}");
        for item in page["projects"][0]["items"].as_array().unwrap() {
            seen.push(item["id"].as_str().unwrap().to_owned());
        }
        match page["next_cursor"].as_str() {
            Some(next) => cursor = Some(next.to_owned()),
            None => break,
        }
    }
    let expected: Vec<String> = (1..=12)
        .filter(|n| *n != 5)
        .map(|n| format!("pg-{n}"))
        .collect();
    assert_eq!(seen, expected);

    // A default call is bounded, names every project, and says where the
    // rest starts.
    let all = node
        .call("issue_list", json!({"all": true, "limit": 3}))
        .await
        .unwrap();
    let projects: Vec<&str> = all["projects"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["project"].as_str().unwrap())
        .collect();
    assert_eq!(projects, [project.as_str(), "o/r"]);
    assert_eq!(all["projects"][0]["total"], 12);
    assert!(all["next_cursor"].is_string());
    let closed = node
        .call("issue_list", json!({"status": "closed"}))
        .await
        .unwrap();
    assert_eq!(closed["projects"][0]["items"][0]["id"], "pg-5", "{closed}");
    assert_eq!(closed["projects"][0]["total"], 1);
    assert_eq!(
        code(&node, "issue_list", json!({"cursor": "pg-1 /gone"})).await,
        "invalid_cursor"
    );
    assert_eq!(
        code(&node, "issue_list", json!({"limit": 0})).await,
        "bad_request"
    );

    // Search pages the same way.
    let mut found = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut args = json!({"query": "T1", "limit": 2});
        if let Some(cursor) = &cursor {
            args["cursor"] = json!(cursor);
        }
        let page = node.call("issue_search", args).await.unwrap();
        assert_eq!(page["total"], 4, "T1, T10, T11, T12: {page}");
        for item in page["items"].as_array().unwrap() {
            found.push(item["id"].as_str().unwrap().to_owned());
        }
        match page["next_cursor"].as_str() {
            Some(next) => cursor = Some(next.to_owned()),
            None => break,
        }
    }
    assert_eq!(found, ["pg-1", "pg-10", "pg-11", "pg-12"]);
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

/// As [`build`], giving up on bd sooner than the 30 s a node waits.
fn build_impatient(setup: &Setup) -> anyhow::Result<Built> {
    ahjo_issue::build_with(
        setup,
        ahjo_issue::Bd::new(BD.get().unwrap())
            .giving_up_after(ahjo_testkit::timeout(std::time::Duration::from_secs(8))),
        ahjo_issue::Gh::new("/nonexistent/gh-must-not-run"),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_busy_store_is_named_with_what_became_of_the_change() {
    let area = Listing {
        build: &build_impatient,
        ..ahjo_issue::LISTING
    };
    let (node, dir) = start_as(area, "busy", "bz", 1).await;
    let refused = async |code: &str, command: &str, args: Value| {
        let error = node.call(command, args).await.unwrap_err();
        assert_eq!(error.code, code, "{}", error.message);
        assert!(error.message.contains("is busy"), "{}", error.message);
        error.message
    };
    let id = std::fs::read_dir(dir.join(".beads"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .find(|name| name.starts_with("bz-"))
        .unwrap();
    let busy = dir.join(".beads/busy");
    // Comments are read of a Bead that has some.
    let comment = json!({"ref": id, "text": "Looked at."});
    node.call("issue_comment", comment).await.unwrap();

    // The change was made, and only reading back the item, then its
    // comments, got no answer.
    for unread in ["list", "comments"] {
        let _ = std::fs::remove_file(&busy);
        std::fs::write(dir.join(".beads/busy-after-change"), unread).unwrap();
        let edit = json!({"ref": id, "title": format!("Not {unread}")});
        let said = refused("change_made", "issue_edit", edit).await;
        assert!(said.contains("was made, so do not repeat it"), "{said}");
        assert!(!said.contains("try again"), "{said}");
        assert_eq!(stored(&dir, &id, "title").trim(), format!("Not {unread}"));
    }

    // Nobody can tell whether a change given up on was made; a read changes
    // nothing, so it can simply be asked again.
    std::fs::write(&busy, "update\ncreate\ncomments\n").unwrap();
    let project = dir.display().to_string();
    let (edited, created, reported, shown) = tokio::join!(
        refused(
            "change_unknown",
            "issue_edit",
            json!({"ref": id, "title": "Again"})
        ),
        refused(
            "change_unknown",
            "issue_create",
            json!({"project": project, "title": "New", "description": "D", "type": "task"}),
        ),
        refused(
            "change_unknown",
            "report_create",
            json!({"text": "It broke", "project": project}),
        ),
        refused("tracker_error", "issue_show", json!({"ref": id})),
    );
    assert!(edited.contains("may have been made or not"), "{edited}");
    assert!(
        created.contains("issue_search a new item's title"),
        "{created}"
    );
    // A search may answer from before the change (ahjo-k1dq.18).
    assert!(
        created.contains("with this store under earlier does not settle it"),
        "{created}"
    );
    assert!(shown.contains("try again in a minute"), "{shown}");
    assert!(!shown.contains("change"), "{shown}");
    let kept = node.call("report_list", json!({})).await.unwrap();
    let report = kept["reports"][0]["id"].as_str().unwrap();
    assert!(reported.contains(report), "{reported}");
    assert!(reported.contains("report_move"), "{reported}");
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}

/// The fake bd answers valid JSON for text of many lines, as bd does.
#[tokio::test(flavor = "multi_thread")]
async fn text_of_several_lines_with_quotes_and_backslashes_reads_back() {
    let (node, dir) = start("issue-text", "ln", 0).await;
    let title = r#"Say "no" to C:\new"#;
    let text = "First \"line\"\nC:\\new\\table\n\nlast";
    let filed = json!({"project": dir.display().to_string(), "title": title,
        "description": text, "type": "task"});
    node.call("issue_create", filed).await.unwrap();
    let comment = json!({"ref": "ln-1", "text": text, "author": "agent-a"});
    node.call("issue_comment", comment).await.unwrap();
    let shown = node.call("issue_show", json!({"ref": "ln-1"})).await;
    let shown = shown.unwrap();
    assert_eq!(shown["item"]["title"], title, "{shown}");
    assert_eq!(shown["comments"][0]["text"], text, "{shown}");
    assert!(
        shown.to_string().contains(&json!(text).to_string()),
        "{shown}"
    );
    let listed = node.call("issue_list", json!({})).await.unwrap();
    assert!(
        listed.to_string().contains(&json!(title).to_string()),
        "{listed}"
    );
    node.stop().await;
    std::fs::remove_dir_all(dir).unwrap();
}
