//! A desk of the program before Ahjo Desk, which kept each in one file, is
//! brought in and written back.
#![cfg(unix)]

mod home;

use std::path::{Path, PathBuf};

use ahjo_desk_contract::{Ask, SHOWN_PATH};
use home::{Home, http};
use serde_json::{Value, json};

const LAMPS: &str = "[desk]\nuser = \"Robin\"\n\
    [desk.desks.lamps]\nname = \"Lamps\"\nprefix = \"L\"\nfirst = 5\nrepo = \"~\"\n";

fn home(more: &str) -> Home {
    let home = Home::new(&format!("{LAMPS}{more}"));
    home.file(".beads/here", "");
    home.beads(&["lamps-1", "lamps-2"]);
    home
}

/// A desk as that program leaves it: every kind of ask and mark, rounds,
/// asks from before it had rounds, fields nobody knows, empty fields and
/// ones left out, readers part way, and updates that still wait.
fn old(home: &Home) -> (PathBuf, Value) {
    let oak = home.file("work/oak.png", "oak");
    let page = home.file("work/page/index.html", "<p>page");
    home.file("work/page/plain.css", "p {}");
    let folder = home.dir.path().join("old");
    let job = home.dir.path().join("work/job");
    let file = format!("file-{}", "ab".repeat(16));
    home.file("old/attachments/L5/pasted-1.png", "pasted");
    home.file(&format!("old/attachments/L5/{file}"), "sent");
    home.file(
        &format!("old/attachments/L5/{file}.json"),
        "{\"name\":\"plan.txt\"}",
    );
    let at = |minute: i64| format!("2026-01-02T03:{minute:02}:00.000+00:00");
    let media = |id: &str, path: &Path| json!({"id": id, "path": path});
    let pin = json!({"id": "d1", "kind": "pin", "text": "here", "color": "#d7b879", "media": "m1",
                     "points": [[0.123_456_789_012_345_68, 0.1 + 0.2]]});
    let first = json!({
            "id": "L5", "bead": "lamps-2", "kind": "decide", "title": "Wood?", "question": "Wood?",
            "recommend": "Oak", "project": "Lamps", "asked_by": "kim",
            "media": [media("m1", &oak)], "options": [], "status": "answered", "comments": [],
            "marks": [pin], "round": 1,
            "answer": {"verdict": "marks", "options": [], "comment": "", "at": at(2)},
            // Numbered by hand once, above the round after it.
            "created_at": at(1), "updated_at": at(2), "revision": 12,
    });
    let decide = json!({
        "id": "L5", "bead": "lamps-1", "kind": "decide", "title": "Which wood?",
        "question": "Which wood?", "recommend": "", "project": "Lamps", "asked_by": "kim",
        "session": "lamps-lead",
        "tmux": {"socket": "/tmp/t", "id": "$1", "created": 7, "pane": "%1"},
        "media": [{"id": "m1", "path": oak, "caption": "Oak", "original": "/gone/oak.mkv"}],
        "options": [{"name": "Oak", "why": "", "media": [], "detail": "hard"},
                    {"name": "Ash", "media": [media("m2", Path::new("/gone/ash.png"))]}],
        "replies": [{"mark": "d1", "text": "Moved.", "done": true, "was": pin,
                     "was_path": oak, "media": "m1"}],
        "compare": "fade", "status": "answered",
        "comments": [{"author": "Robin", "text": "Hm.", "at": at(5)},
                     {"author": "kim", "text": "So?", "at": at(6), "session": "lamps-lead"}],
        "marks": [], "round": 2,
        "answer": {"verdict": "pick", "options": ["Oak"], "comment": "", "at": at(7),
                   "attachments": [
                       {"id": "pasted-1.png", "path": folder.join("attachments/L5/pasted-1.png")},
                       {"id": file, "path": "/moved/since", "name": "plan.txt"}]},
        "created_at": at(4), "updated_at": at(7), "revision": 7,
        "history": [first],
    });
    let text = "One lamp.\nTwo lamps.";
    let doc = json!({
        "id": "L6", "bead": "lamps-1", "kind": "look", "title": "Read it", "question": "Read it",
        "recommend": "", "project": "Lamps", "asked_by": "kim", "media": [media("m1", &page)],
        "options": [], "doc": {"name": "plan", "text": text}, "status": "open", "comments": [],
        "marks": [{"id": "d1", "kind": "rewrite", "text": "Three", "start": 10, "end": 13,
                   "quote": "Two", "line": 2, "before": "One lamp.\n", "after": " lamps."}],
        // From before the program had rounds.
        "answer": null, "created_at": at(8), "updated_at": at(8), "revision": 8,
    });
    let question = |id: &str| {
        json!({"id": id, "title": id, "question": "", "recommend": "", "media": [],
               "options": [{"name": "Yes", "why": "", "media": []}]})
    };
    let grill = json!({
        "id": "L7", "bead": "lamps-2", "kind": "grill", "title": "Rounds", "question": "Rounds",
        "recommend": "", "project": "Lamps", "asked_by": "kim", "media": [], "options": [],
        "questions": [question("q1"), question("q2")], "status": "closed", "comments": [],
        "marks": [], "round": 1, "history": [],
        "answer": {"verdict": "grill", "options": [], "comment": "", "at": at(9),
                   "answers": {"q1": {"pick": "Yes", "comment": "", "rec": true},
                               "q2": {"pick": null, "comment": "No."}}},
        "created_at": at(9), "updated_at": at(9), "revision": 9,
    });
    let hands = json!({
        "id": "L8", "bead": "lamps-1", "kind": "hands", "title": "Fit it", "question": "Fit it",
        "recommend": "", "project": "Lamps", "asked_by": "kim", "media": [], "options": [],
        "folder": job, "status": "open", "comments": [], "marks": [], "round": 1, "history": [],
        "answer": null, "check": {"running": true, "at": at(10)},
        "created_at": at(10), "updated_at": at(10), "revision": 10,
    });
    let notice = json!({
        "id": "L9", "bead": "lamps-2", "kind": "completion", "title": "Done", "question": "Done",
        "recommend": "", "project": "Lamps", "asked_by": "kim", "media": [], "options": [],
        "ending": "finished", "outcome": "Lit.", "evidence": "Seen.", "retro": "",
        "status": "dropped", "dropped": {"at": at(11), "comment": ""}, "comments": [],
        "marks": [], "round": 1, "history": [], "answer": null,
        "created_at": at(11), "updated_at": at(11), "revision": 11, "mood": {"calm": [1]},
    });
    let state = json!({
        "next": 12, "sequence": 14, "version": "x",
        "asks": {"L5": decide, "L6": doc, "L7": grill, "L8": hands, "L9": notice},
        "cursors": {"lead": 9, "all": 14, "new": 0},
        "outbox": [{"id": "L5:7", "bead": "lamps-1",
                    "text": "L5 Robin: picked Oak (desk show L5)", "by": "hand"},
                   {"id": "L7:9", "bead": "lamps-2", "text": null}],
        "brain": ["L7", "L5", "L7"],
    });
    home.file(
        "old/state.json",
        serde_json::to_string_pretty(&state).unwrap(),
    );
    (folder, state)
}

fn import(home: &Home, folder: &Path) -> String {
    home.desk(&["import", folder.to_str().unwrap()])
}

/// What an export to a new folder says, and the file it wrote.
fn export(home: &Home, name: &str) -> (String, Value) {
    let folder = home.dir.path().join(name);
    let said = home.desk(&["export", "--state", folder.to_str().unwrap()]);
    let text = std::fs::read(folder.join("state.json")).unwrap();
    (said, serde_json::from_slice(&text).unwrap())
}

fn show(home: &Home, id: &str) -> Ask {
    serde_json::from_str(&home.desk(&["show", id, "--json"])).unwrap()
}

#[test]
fn a_desk_brought_in_comes_back_as_it_was_and_is_brought_once() {
    let home = home("");
    let (folder, state) = old(&home);
    let before = std::fs::read(folder.join("state.json")).unwrap();

    let said = import(&home, &folder);
    for part in [
        "holds the 5 asks",
        "in 6 rounds",
        "4 updates",
        "version (1)",
        "mood (1)",
        "options.detail (1)",
        "media.original (1)",
        "L5 m2: cannot read /gone/ash.png",
    ] {
        assert!(said.contains(part), "{part}: {said}");
    }
    assert!(import(&home, &folder).contains("nothing was added"));
    let (said, back) = export(&home, "back");
    assert_eq!(back, state);
    assert!(!said.contains("Left out"), "{said}");
    for name in [
        "L5/pasted-1.png",
        &format!("L5/file-{}.json", "ab".repeat(16)),
    ] {
        let name = format!("attachments/{name}");
        let there = std::fs::read(home.dir.path().join("back").join(&name)).unwrap();
        assert_eq!(there, std::fs::read(folder.join(&name)).unwrap());
    }
    assert_eq!(std::fs::read(folder.join("state.json")).unwrap(), before);

    // Nor is a file outside the desk's folders taken for one of its own.
    let mut outside = state.clone();
    outside["asks"]["L5"]["answer"]["attachments"][0]["id"] = json!("../../../secret");
    home.file("outside/state.json", outside.to_string());
    let (_, said, code) = home.run(&["import", "outside"]);
    assert!(code == 1 && said.contains("secret"), "{said}");

    // Nothing is mixed into asks that are there, nor written over a folder.
    let args = ["import", folder.to_str().unwrap()];
    let mut changed = state.clone();
    changed["next"] = json!(20);
    home.file("old/state.json", changed.to_string());
    let (_, said, code) = home.run(&args);
    assert!(code == 1 && said.contains("nothing is added"), "{said}");
    let (_, said, code) = home.run(&["export", "--state", "back"]);
    assert!(code == 1 && said.contains("not empty"), "{said}");
    let _server = home.serve();
    let (_, said, code) = home.run(&args);
    assert!(code == 1 && said.contains("is in use"), "{said}");
}

#[test]
fn a_page_whose_folder_cannot_be_brought_comes_alone_and_that_is_said() {
    let home = home("");
    let (folder, mut state) = old(&home);
    // Two asks show it.
    state["asks"]["L9"]["media"] = state["asks"]["L6"]["media"].clone();
    home.file("old/state.json", state.to_string());
    home.file("else/plan.txt", "not the page's");
    let beside = home.dir.path().join("work/page/else");
    std::os::unix::fs::symlink(home.dir.path().join("else"), beside).unwrap();

    let said = import(&home, &folder);
    let (lacks, alone) = said.split_once("Brought without the other").unwrap();
    assert!(
        alone.contains("L6 m1: ") && alone.contains("L9 m1: "),
        "{said}"
    );
    // Not "L6" alone: the folder's random name may hold that.
    assert!(!lacks.contains("L6 m1: "), "{said}");
    let _server = home.serve();
    let page = format!("GET {SHOWN_PATH}/lamps/L6/1/m1/index.html");
    assert!(http(&home, &page, b"").body.starts_with(b"<p>page"));
    assert_eq!(show(&home, "L6").now.posted.media[0].files.len(), 1);
}

#[test]
fn a_desk_brought_in_goes_on_where_it_was() {
    let home = home("");
    let (folder, _) = old(&home);
    import(&home, &folder);
    let server = home.serve();

    let ask = show(&home, "L5");
    assert_eq!((ask.now.round, ask.history.len(), ask.revision), (2, 1, 7));
    assert!(ask.now.comments[0].is_user && !ask.now.comments[1].is_user);
    let files = ask.now.answer.unwrap().attachments;
    let names: Vec<&str> = files.iter().map(|file| &*file.name).collect();
    assert_eq!(names, ["pasted-1.png", "plan.txt"]);
    let picture = format!("GET {SHOWN_PATH}/lamps/L5/1/m1/oak.png");
    assert_eq!(http(&home, &picture, b"").body, b"oak");
    let sheet = format!("GET {SHOWN_PATH}/lamps/L6/1/m1/plain.css");
    assert_eq!(http(&home, &sheet, b"").body, b"p {}");
    assert!(home.desk(&["show", "L8"]).contains("did not finish"));

    let unread = |reader: &str| {
        let said = home.desk(&["inbox", "--as", reader]);
        let ids = said.lines().filter_map(|line| line.split(' ').next());
        ids.map(str::to_owned).collect::<Vec<_>>()
    };
    assert_eq!(unread("lead"), ["L8", "L9"]);
    assert_eq!(unread("all"), [""]);
    assert_eq!(unread("new"), ["L5", "L6", "L7", "L8", "L9"]);

    let comments = || std::fs::read_to_string(home.dir.path().join("beads/lamps-1/comments"));
    home.until("the Bead is told", || {
        comments().unwrap().contains("[desk:L5:7]")
    });
    drop(server);
    let _server = home.serve();
    let label = home.dir.path().join("beads/lamps-1/needs-user");
    let posted = home.desk(&["ask", "--bead", "lamps-1", "--title", "Next?"]);
    assert!(posted.starts_with("L12 "), "{posted}");
    assert_eq!(show(&home, "L12").revision, 15);
    home.until("its Bead has the ask", || {
        label.parent().unwrap().join("ask-L12").exists()
    });
    assert_eq!(comments().unwrap().matches("picked Oak").count(), 1);
}

#[test]
fn what_is_done_after_the_import_is_written_back_too() {
    let home = home("");
    let (folder, state) = old(&home);
    import(&home, &folder);
    home.file("bd-fails", "away");
    let server = home.serve();
    home.desk(&["answer", "L6", "--verdict", "accept", "--comment", "Fine."]);
    home.desk(&["answer", "L6", "--verdict", "send back", "--comment", "No."]);
    home.desk(&["reply", "L6", "Again.", "--author", "kim"]);
    home.desk(&["close", "L5"]);
    let round = ["ask", "--round", "L7", "--title", "More", "--kind", "look"];
    home.desk(&[&round[..], &["--media", "work/oak.png"]].concat());
    home.desk(&["take", "L7", "--session", "other"]);
    drop(server);

    let (said, back) = export(&home, "back");
    assert!(said.contains("L6 round 1: the answer of "), "{said}");
    let (was, asks) = (&state["asks"], &back["asks"]);
    let answer = &asks["L6"]["answer"];
    assert_eq!(
        (&answer["verdict"], &answer["comment"]),
        (&json!("send back"), &json!("No."))
    );
    assert!(answer.get("by").is_none() && asks["L6"].get("round").is_none());
    assert_eq!(asks["L6"]["status"], "answered");
    assert_eq!(asks["L6"]["comments"][0]["author"], "kim");
    assert_eq!(asks["L6"]["marks"], was["L6"]["marks"]);

    let mut closed = was["L5"].clone();
    closed["status"] = json!("closed");
    for field in ["revision", "updated_at"] {
        closed[field] = asks["L5"][field].clone();
    }
    assert_eq!(asks["L5"], closed);

    let mut before = was["L7"].clone();
    before.as_object_mut().unwrap().remove("history");
    let next = &asks["L7"];
    assert_eq!(next["history"], json!([before]));
    assert_eq!(
        (&next["round"], &next["session"]),
        (&json!(2), &json!("other"))
    );
    let picture = next["media"][0]["path"].as_str().unwrap();
    assert!(picture.starts_with(home.dir.path().join("back").to_str().unwrap()));
    assert_eq!(std::fs::read(picture).unwrap(), b"oak");
    for id in ["L8", "L9"] {
        assert_eq!(asks[id], was[id]);
    }

    let last = &asks["L7"]["revision"];
    assert_eq!((&back["next"], &back["sequence"]), (&json!(12), last));
    assert!(last.as_i64() > Some(19), "{last}");
    let waits = back["outbox"].as_array().unwrap();
    assert_eq!(waits[..2], state["outbox"].as_array().unwrap()[..]);
    let answered = waits
        .iter()
        .filter(|it| it["bead"] == "lamps-1" && it["text"] != Value::Null);
    let said: Vec<&str> = answered.map(|it| it["text"].as_str().unwrap()).collect();
    assert_eq!(said.len(), 3);
    assert!(said[2].starts_with("L6 Robin: another round"), "{said:?}");
    assert_eq!(back["brain"], state["brain"]);
}

#[test]
fn an_export_names_what_is_no_longer_kept_from_chats() {
    let home = home("not_for_chats = true\n");
    let server = home.serve();
    let ask = ["ask", "--bead", "lamps-1", "--title", "Which?"];
    home.desk(&ask);
    home.desk(&[&ask[..], &["--not-for-chats"]].concat());
    drop(server);
    let (said, back) = export(&home, "back");
    assert!(said.contains("all of it was kept from chats"), "{said}");
    assert!(
        said.contains("L6 round 1: it was kept from chats"),
        "{said}"
    );
    assert!(!said.contains("L5 round"), "{said}");
    assert!(back["asks"]["L6"].get("not_for_chats").is_none());
}
