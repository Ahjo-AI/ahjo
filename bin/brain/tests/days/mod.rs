//! What came of the pages in some days, and who the commits say did it.

use serde_json::json;

use super::*;

impl Home {
    /// Commits all there is as if at `time`.
    pub(super) fn commit_at(&self, time: &str, message: &str) {
        self.git(&["add", "-A"]);
        let committed = format!("--date={time}");
        let done = Command::new("git")
            .arg("-C")
            .arg(self.pages())
            .args(["commit", "-q", "-m", message, &committed])
            .env("GIT_COMMITTER_DATE", time)
            .env("GIT_CONFIG_GLOBAL", self.dir.path().join("none"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .status();
        assert!(done.unwrap().success());
    }
}

#[test]
fn days_tell_what_came_of_the_pages_and_who_did_it_where_that_is_recorded() {
    let home = in_git(GOOD);
    // A chat that was let in once, and is no longer, has signed all the same.
    let connectors = json!({"schema": 1, "connectors": [{"name": "pine", "sha256": "0".repeat(64),
        "may": ["write"], "made": "2031-01-01T00:00:00Z", "expires": "2031-01-02T00:00:00Z",
        "revoked": "2031-01-01T00:00:00Z"}]});
    let data = home.config().join("data");
    std::fs::create_dir_all(&data).unwrap();
    std::fs::write(data.join("connectors.json"), connectors.to_string()).unwrap();

    let desk = "---\nkind: research\norigin: desk\nsummary: \"Asked\"\n---\n# Which wood\n";
    home.write("evidence/desk-wood.md", desk);
    home.commit_at("2031-02-01T12:00:00Z", "Ask of wood (pine)");
    home.write("knowledge/boats/oakum.md", NOTE);
    // 01:00 the next day in Helsinki.
    home.commit_at("2031-02-01T23:00:00Z", "Of oakum (ChatGPT)");
    home.write("knowledge/boats/oakum.md", &format!("{NOTE}\nMore.\n"));
    home.commit_at(
        "2031-02-03T12:00:00Z",
        "More of it (ahjo-x1)\n\nCo-Authored-By: Birch 5 <birch@example.invalid>",
    );
    home.write("knowledge/boats/oakum.md", &format!("{NOTE}\nLess.\n"));
    home.commit_at("2031-02-03T13:00:00Z", "Less of it (ahjo-x2)");
    let _serving = home.serve();

    let span = json!({"from": "2031-02-02", "to": "2031-02-04", "zone": "Europe/Helsinki"});
    let listed = home.call("day_list", &json!({ "span": span }));
    let oakum = "knowledge/boats/oakum.md";
    assert_eq!(
        listed,
        json!({"zone": "Europe/Helsinki", "reordered": 0, "days": [
            {"day": "2031-02-02", "pages": [oakum]},
            {"day": "2031-02-03", "pages": [oakum]},
            {"day": "2031-02-04", "pages": []},
        ]})
    );
    // As an app from before spans asks and reads it.
    let days = home.call("day_list", &json!({}));
    assert!(days.get("zone").is_none(), "{days}");
    let last = days["days"].as_array().unwrap().last().unwrap();
    assert!(last.get("gone").is_none(), "{last}");

    let all = home.call("span_show", &json!({ "span": span }));
    assert_eq!(all["span"], span);
    let [page] = all["pages"].as_array().unwrap().as_slice() else {
        panic!("{all}");
    };
    assert_eq!(
        (&page["path"], &page["became"], &page["title"]),
        (&json!(oakum), &json!("made"), &json!("A note"))
    );
    assert_eq!(page["commits"].as_array().unwrap().len(), 3);
    assert!(page.get("after").is_none(), "no texts but of one page");
    let commits = all["commits"].as_array().unwrap();
    let by: Vec<&Value> = commits.iter().map(|commit| &commit["by"]).collect();
    // A bead's name in brackets is nobody's.
    assert_eq!(by, [&Value::Null, &json!("Birch 5"), &json!("ChatGPT")]);
    assert_eq!(commits[2]["day"], "2031-02-02");
    assert_eq!(commits[2]["author"], "Robin");

    let one = home.call("span_show", &json!({"span": span, "page": "oakum"}));
    assert_eq!(one["pages"][0]["after"], format!("{NOTE}\nLess.\n"));
    assert!(one["pages"][0].get("before").is_none(), "{one}");

    let span = json!({"from": "2031-02-01", "to": "2031-02-01", "zone": "Europe/Helsinki"});
    let first = home.call("span_show", &json!({ "span": span }));
    assert_eq!(first["pages"].as_array().unwrap().len(), 1, "{first}");
    assert_eq!(first["pages"][0]["is_desk"], true);
    assert_eq!(first["commits"][0]["by"], "pine");

    let asked = ["--from", "2031-02-01", "--to", "2031-02-04"];
    let asked = [&["days"], &asked[..], &["--zone", "Europe/Helsinki"]].concat();
    assert_eq!(
        home.brain(&asked),
        "2031-02-01 to 2031-02-04, Europe/Helsinki\n\
         made     evidence/desk-wood.md  (1 change, a desk record)\n\
         made     knowledge/boats/oakum.md  (3 changes)\n"
    );
    let of_one = home.brain(&[&asked[..], &["oakum"]].concat());
    holds(
        &of_one,
        &[
            "by ChatGPT, in the name of Robin  Of oakum (ChatGPT)",
            "by whom is not known, in the name of Robin  Less of it",
        ],
    );
    // The machine's own time zone, and thirty days when not told which.
    let mut here = home.command(&["days", "--to", "2031-02-28"]);
    here.env("TZ", "Asia/Tokyo");
    let (out, err, code) = ran(here);
    assert_eq!((err.as_str(), code), ("", 0));
    assert!(
        out.starts_with("2031-01-30 to 2031-02-28, Asia/Tokyo\n"),
        "{out}"
    );
    let (_, err, code) = home.run(&["days", "--zone", "Mars/Olympus"]);
    assert_eq!(code, 2);
    holds(&err, &["Mars/Olympus is no time zone"]);
}

/// Whichever command makes it, and as a tool; a person's own says nothing.
#[cfg(unix)]
#[test]
fn a_change_says_which_agents_session_made_it() {
    let home = in_git(GOOD);
    let _serving = home.serve();
    let agent = |args: &[&str]| {
        let (out, err, code) = ran(home.by_an_agent(&[args, &["--json"]].concat()));
        assert_eq!((err.as_str(), code), ("", 0), "{args:?}: {out}");
        serde_json::from_str::<Value>(&out).unwrap()
    };
    let (is, was) = ("knowledge/boats/oakum.md", "knowledge/boats/tow.md");
    home.write("note", NOTE);
    let note = home.pages().join("note");
    let note = note.to_str().unwrap();
    agent(&["write", was, "-m", "write", "--new", "--file", note]);
    std::fs::remove_file(note).unwrap();
    let edited = agent(&[
        "edit", "tow", "-m", "edit", "--old", "# A note", "--new", "# Tow",
    ]);
    let base = edited["version"].as_str().unwrap();
    let moved = agent(&["move", "tow", is, "-m", "move", "--base", base]);
    let base = moved["version"].as_str().unwrap();
    agent(&["delete", "oakum", "-m", "delete", "--base", base]);
    home.write(is, NOTE);
    agent(&["commit", "-m", "commit", is]);
    let mut tools = agent::Agent::of(home.by_an_agent(&["mcp"]));
    let edits = json!([{"old_text": "# A note", "new_text": "# Oakum"}]);
    tools.calls(
        "brain_edit_page",
        json!({"slug": "oakum", "edits": edits, "message": "tool"}),
    );
    tools.calls("brain_propose_context", json!({"text": "Tar it."}));
    home.brain(&[
        "edit", "oakum", "-m", "own", "--old", "Oakum", "--new", "Rope",
    ]);

    let days = home.json(&["days"]);
    let mut by: Vec<(&str, Option<&str>)> = (days["commits"].as_array().unwrap().iter())
        .map(|it| (it["message"].as_str().unwrap(), it["by"].as_str()))
        .collect();
    by.sort_unstable();
    let lead = Some("lead ($3) · openai-codex");
    assert_eq!(
        by,
        [
            ("Inbox: Tar it.", lead),
            ("commit", lead),
            ("delete", lead),
            ("edit", lead),
            ("first", None),
            ("move", lead),
            ("own", None),
            ("tool", lead),
            ("write", lead),
        ]
    );
    holds(
        &home.brain(&["days", "oakum"]),
        &[
            "by lead ($3) · openai-codex, in the name of Robin  tool",
            "by whom is not known, in the name of Robin  own",
        ],
    );
}

/// The brain is pushed, and its commits stay.
#[cfg(unix)]
#[test]
fn a_change_from_a_private_workspace_does_not_name_its_session() {
    let home = in_git(GOOD);
    let _serving = home.serve();
    let node = home.config().parent().unwrap().to_owned();
    let list = node.join("private.json");
    std::fs::write(
        node.join("config.toml"),
        format!("[terminals]\nprivate_workspaces = {list:?}\n"),
    )
    .unwrap();
    let change = |old: &str, new: &str| {
        let edit = ["edit", "hull", "-m", new, "--old", old, "--new", new];
        let (out, err, code) = ran(home.by_an_agent(&edit));
        assert_eq!((err.as_str(), code), ("", 0), "{out}");
    };
    let root = |folder: &std::path::Path| {
        std::fs::write(&list, json!({"roots": [{"path": folder}]}).to_string()).unwrap();
    };
    // No list to read, then one with the session's folder.
    change("# Hull", "# No list");
    root(&home.dir.path().canonicalize().unwrap());
    change("# No list", "# Private");
    let edits = json!([{"old_text": "# Private", "new_text": "# Tool"}]);
    agent::Agent::of(home.by_an_agent(&["mcp"])).calls(
        "brain_edit_page",
        json!({"slug": "hull", "edits": edits, "message": "# Tool"}),
    );
    let said = home.git(&["log", "--format=%B"]);
    assert!(!said.contains("lead") && !said.contains("$3"), "{said}");
    let label = "Ahjo-Agent: openai-codex\n";
    assert_eq!(said.matches(label).count(), 3, "{said}");
    root(&node);
    change("# Tool", "# Open");
    holds(
        &home.git(&["log", "-1", "--format=%B"]),
        &["Ahjo-Agent: lead ($3) · openai-codex"],
    );
}
