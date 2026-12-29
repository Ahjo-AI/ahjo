//! Answers the user stores without sending: theirs alone until they go.
#![cfg(unix)]

mod home;

use std::time::{Duration, Instant};

use ahjo_desk_contract::{
    ATTACHED_PATH, AskShow, Copied, DeskWait, DiscussionDrop, DiscussionTake, Outcome, Status,
    Stored, StoredDiscuss, StoredDrop, StoredList, StoredListed, StoredRef, StoredSave, StoredSend,
    Telling, TypedCommand, UntoldEnd, UntoldList, UntoldTake, Verdict,
};
use home::{Home, http};

const LAMPS: &str = "[desk]\nuser = \"Robin\"\n\
    [desk.desks.lamps]\nname = \"Lamps\"\nprefix = \"L\"\nrepo = \"~\"\n\
    brain = { folder = \"desk/lamps\", root = \"~/notes\" }\n";

/// A desk that tells a Bead and a brain, both fakes that keep what they get.
fn lamps() -> Home {
    let home = Home::new(LAMPS);
    home.file(".beads/here", "");
    home.beads(&["lamps-1"]);
    home.program("brain", r#"echo "$*" >> "$HOME/brain-runs""#);
    home
}

fn ask(home: &Home) {
    let words = ["ask", "--bead", "lamps-1", "--title", "Which wood?"];
    let more = [
        "--session",
        "lamp-maker",
        "--option",
        "Oak",
        "--option",
        "Ash",
    ];
    home.desk(&[&words[..], &more[..]].concat());
}

fn answer(id: &str, option: &str) -> StoredSave {
    StoredSave {
        desk: None,
        id: id.into(),
        round: 1,
        stored: 0,
        verdict: Verdict::Pick,
        options: vec![option.into()],
        comment: "secretly".into(),
        answers: Default::default(),
        attachments: Vec::new(),
        marks: Vec::new(),
    }
}

fn listed(home: &Home) -> StoredListed {
    home.call(&StoredList::default()).unwrap()
}

fn named(stored: &[Stored]) -> Vec<StoredRef> {
    let one = |it: &Stored| StoredRef {
        desk: it.desk.clone(),
        id: it.id.clone(),
        change: it.change,
    };
    stored.iter().map(one).collect()
}

fn read(home: &Home, path: &str) -> String {
    std::fs::read_to_string(home.dir.path().join(path)).unwrap_or_default()
}

#[test]
fn a_stored_answer_is_shown_to_no_agent_and_told_to_nobody() {
    let home = lamps();
    let server = home.serve();
    ask(&home);
    home.until("its Bead is marked", || {
        home.dir.path().join("beads/lamps-1/ask-L1").exists()
    });
    home.desk(&["inbox", "--as", "watcher"]);
    let seen = |home: &Home| {
        [
            &["show", "L1"][..],
            &["show", "L1", "--json"],
            &["list"],
            &["list", "--json"],
            &["search", "wood", "--json"],
            &["inbox", "--as", "watcher"],
        ]
        .map(|args| home.desk(args))
    };
    let before = seen(&home);
    let stored = home.call(&answer("L1", "Oak")).unwrap();
    assert_eq!(
        (stored.refused, stored.answer.comment),
        (None, "secretly".into())
    );
    assert_eq!(seen(&home), before);
    let found = home.desk(&["search", "secretly", "--json"]);
    assert_eq!(found.trim(), r#"{"asks":[],"total":0}"#);
    // Whoever waits for the answer goes on waiting.
    let (out, _, code) = home.run(&["wait", "L1", "--timeout", "1"]);
    assert!(code != 0 && !out.contains("Oak"), "{code} {out}");

    // Another client sees it, and so does whoever comes after a restart.
    drop(server);
    let _server = home.serve();
    let there = listed(&home).stored;
    assert_eq!(there.len(), 1);
    assert_eq!((&*there[0].id, &*there[0].answer.options[0]), ("L1", "Oak"));
    assert_eq!(seen(&home), before);
    // One answer sent after it: whoever was told of that one was told of none before it.
    ask(&home);
    home.desk(&["answer", "L2", "--pick", "Ash"]);
    home.until("the other is told", || {
        read(&home, "beads/lamps-1/comments").contains("L2 Robin")
            && read(&home, "brain-runs").ends_with('\n')
            && read(&home, ".config/ahjo/desk/data/last-answer").ends_with(" 1\n")
    });
    let told = read(&home, "beads/lamps-1/comments") + &read(&home, "brain-runs");
    assert!(!told.contains("L1"), "{told}");
    assert!(
        !home
            .dir
            .path()
            .join("notes/desk/lamps/desk-lamps-l1.md")
            .exists()
    );

    // What an agent records for the user leaves what the user stored.
    home.desk(&["answer", "L1", "--pick", "Ash"]);
    let there = listed(&home).stored;
    let why = there[0].refused.as_deref().unwrap_or_default();
    assert!(why.contains("L1 is answered"), "{why}");
}

#[test]
fn several_stored_answers_go_each_once_and_one_refused_stays() {
    let home = lamps();
    let _server = home.serve();
    for option in ["Oak", "Ash", "Oak"] {
        ask(&home);
        let id = format!("L{}", home.desk(&["list"]).lines().count());
        home.call(&answer(&id, option)).unwrap();
    }
    // L1 is stored again after it was read, and L2 has a new round.
    let shown = named(&listed(&home).stored);
    home.desk(&["ask", "--round", "L2", "--title", "Which ash?"]);
    let send = |asks: Vec<StoredRef>| {
        let via = Some("the browser page".into());
        home.call(&StoredSend {
            asks,
            via,
            to_tell: false,
        })
        .unwrap()
    };
    let done = send(shown.clone());
    let sent: Vec<&str> = done.sent.iter().map(|it| &*it.ask.id).collect();
    assert_eq!(sent, ["L1", "L3"]);
    assert!(
        done.sent
            .iter()
            .all(|it| it.ask.now.status == Status::Answered)
    );
    assert_eq!(done.refused.len(), 1);
    assert!(
        done.refused[0].why.contains("new round"),
        "{:?}",
        done.refused
    );
    let left = listed(&home).stored;
    assert_eq!((left.len(), &*left[0].id, left[0].round), (1, "L2", 1));
    assert_eq!(left[0].refused, Some(done.refused[0].why.clone()));
    // Pressed twice, sent once.
    let again = send(shown);
    assert_eq!((again.sent.len(), again.refused.len()), (0, 1));
    home.until("the Bead is told", || {
        let told = read(&home, "beads/lamps-1/comments");
        ["L1", "L3"]
            .iter()
            .all(|id| told.contains(&format!("{id} Robin")))
    });
    let told = read(&home, "beads/lamps-1/comments");
    assert_eq!(told.matches("secretly").count(), 2, "{told}");
    assert!(!told.contains("L2 Robin"), "{told}");
    // Their session is to be told as of any answer given in the browser.
    let untold = home.call(&UntoldList { desk: None }).unwrap();
    let untold: Vec<String> = untold.asks.into_iter().map(|it| it.id).collect();
    assert_eq!(untold, ["L1", "L3"]);
}

#[test]
fn an_open_app_hears_of_a_stored_answer_and_an_agent_that_waits_does_not() {
    let home = lamps();
    let _server = home.serve();
    ask(&home);
    let first = home
        .call(&DeskWait {
            stored: Some(0),
            ..DeskWait::default()
        })
        .unwrap();
    let wait = |stored: Option<i64>, seconds: f64| {
        let asked = DeskWait {
            after: Some(first.change),
            stored,
            seconds: Some(seconds),
            ..DeskWait::default()
        };
        home.call(&asked).unwrap()
    };
    std::thread::scope(|scope| {
        let app = scope.spawn(|| (wait(first.stored, 20.), Instant::now()));
        let agent = scope.spawn(|| wait(None, 3.));
        std::thread::sleep(Duration::from_millis(300));
        home.call(&answer("L1", "Oak")).unwrap();
        let stored = Instant::now();
        let (now, heard) = app.join().unwrap();
        assert!(now.stored > first.stored && now.change == first.change);
        assert!(heard.saturating_duration_since(stored) < Duration::from_secs(10));
        assert_eq!(agent.join().unwrap().stored, None);
    });
}

#[test]
fn thinking_goes_to_one_session_once_and_stays_stored() {
    let home = lamps();
    let _server = home.serve();
    ask(&home);
    ask(&home);
    let request = format!("POST {ATTACHED_PATH}?name=my%20plan.txt\nContent-Length: 4");
    let page = http(&home, &request, b"plan");
    let plan: Copied = serde_json::from_slice(&page.body).unwrap();
    let mut with_file = answer("L1", "Oak");
    with_file.attachments = vec![plan.clone()];
    home.call(&with_file).unwrap();
    home.call(&answer("L2", "Ash")).unwrap();
    let start = |asks: Vec<StoredRef>, tells: bool| {
        home.call(&StoredDiscuss {
            asks,
            session: "carpenter".into(),
            note: "Do these fit?".into(),
            tells,
        })
    };
    let discuss = |asks| start(asks, false).map(|it| it.discussion);
    let shown = named(&listed(&home).stored);
    let made = discuss(shown.clone()).unwrap();
    let take = |id: i64| home.call(&DiscussionTake { id }).unwrap().text;
    let untold = home.call(&UntoldList { desk: None }).unwrap();
    assert_eq!(
        (untold.asks.len(), untold.discussions),
        (0, vec![made.clone()])
    );
    let text = take(made.id).unwrap();
    for part in [
        "[from Ahjo Desk · Robin's thinking on L1, L2]\n",
        "not decisions",
        "Start nothing",
        "Robin's note: Do these fit?",
        "Robin: picked Oak",
        "Robin: picked Ash",
        "my plan.txt: http://",
    ] {
        assert!(text.contains(part), "{part} is not in {text}");
    }
    assert_eq!(take(made.id), None, "one app tells it");
    let left = listed(&home).stored;
    assert_eq!(named(&left), shown, "they stay stored");
    for id in ["L1", "L2"] {
        let desk = None;
        let ask = home
            .call(&AskShow {
                desk,
                id: id.into(),
            })
            .unwrap();
        assert_eq!((ask.now.status, ask.now.answer), (Status::Open, None));
    }
    assert_eq!(read(&home, "beads/lamps-1/comments"), "");

    // An app that tells the session itself is given the text at once, alone.
    let told = start(shown.clone(), true).unwrap();
    assert_eq!(told.text, Some(text));
    assert_eq!(take(told.discussion.id), None);

    // One that could not be told is no longer to be.
    let lost = discuss(shown.clone()).unwrap();
    home.call(&DiscussionDrop { id: lost.id }).unwrap();
    assert_eq!(take(lost.id), None);
    // Of an answer changed since, nothing is shared.
    let again = StoredSave {
        stored: shown[1].change,
        ..answer("L2", "Oak")
    };
    home.call(&again).unwrap();
    assert_eq!(discuss(shown.clone()).unwrap_err().code, "stored_changed");
    // Nor is what was not seen dropped.
    home.call(&StoredDrop { asks: shown }).unwrap();
    let left = listed(&home).stored;
    assert_eq!((left.len(), &*left[0].answer.options[0]), (1, "Oak"));
}

/// What happens to an answer between the asking and the telling is told as it
/// then is, or not at all.
#[test]
fn a_discussion_that_waited_is_told_as_the_answers_then_stand() {
    let home = lamps();
    let _server = home.serve();
    for id in ["L1", "L2", "L3"] {
        ask(&home);
        home.call(&answer(id, "Oak")).unwrap();
    }
    let shown = named(&listed(&home).stored);
    let discuss = |asks: &[StoredRef]| {
        let asked = StoredDiscuss {
            asks: asks.to_vec(),
            session: "carpenter".into(),
            note: String::new(),
            tells: false,
        };
        home.call(&asked).unwrap().discussion.id
    };
    let take = |id: i64| home.call(&DiscussionTake { id }).unwrap().text;
    let waits = |home: &Home| home.call(&UntoldList { desk: None }).unwrap().discussions;
    let (all, one) = (discuss(&shown), discuss(&shown[..1]));
    // L1 is dropped, L2 stored anew and L3 sent.
    let drop = StoredDrop {
        asks: shown[..1].to_vec(),
    };
    home.call(&drop).unwrap();
    let again = StoredSave {
        stored: shown[1].change,
        ..answer("L2", "Ash")
    };
    home.call(&again).unwrap();
    let send = StoredSend {
        asks: shown[2..].to_vec(),
        via: None,
        to_tell: false,
    };
    home.call(&send).unwrap();
    assert_eq!(waits(&home).len(), 1, "nothing is left of the other");
    assert_eq!(take(one), None);
    let text = take(all).unwrap();
    assert!(text.contains("thinking on L2]"), "{text}");
    assert!(text.contains("Robin: picked Ash"), "{text}");
    // Nor does an answer stored later take up a discussion that is over.
    let last = named(&listed(&home).stored);
    let gone = discuss(&last);
    home.call(&StoredDrop { asks: last }).unwrap();
    home.call(&answer("L2", "Oak")).unwrap();
    assert_eq!((waits(&home).len(), take(gone)), (0, None));
}

/// A Desk app that sends may never hear that it did: the desk keeps who is
/// still to be told.
#[test]
fn a_telling_waits_on_the_desk_for_the_app_that_takes_it() {
    let home = lamps();
    let _server = home.serve();
    ask(&home);
    home.call(&answer("L1", "Oak")).unwrap();
    let send = StoredSend {
        asks: named(&listed(&home).stored),
        via: None,
        to_tell: true,
    };
    assert_eq!(
        home.call(&send).unwrap().sent[0]
            .ask
            .now
            .answer
            .as_ref()
            .unwrap()
            .via,
        None
    );
    let again = home.call(&send).unwrap();
    assert_eq!((again.sent.len(), again.refused.len()), (0, 0));
    let take = || {
        let asked = UntoldTake {
            desk: None,
            id: "L1".into(),
            round: 1,
            again: None,
        };
        let taken = home.call(&asked).unwrap();
        taken.ask.map(|_| taken.claim)
    };
    let end = |claim: &str, outcome| {
        let asked = UntoldEnd {
            desk: None,
            id: "L1".into(),
            claim: claim.into(),
            outcome,
            why: String::new(),
        };
        home.call(&asked).unwrap().ended
    };
    let kept = || {
        let untold = home.call(&UntoldList { desk: None }).unwrap().asks;
        untold.first().map(|it| it.telling)
    };
    assert_eq!(kept(), Some(Telling::Free));
    let first = take().unwrap();
    assert_eq!((take(), kept()), (None, Some(Telling::Held)));
    assert!(end(&first, Outcome::NotSent));
    let second = take().expect("nothing of it was sent");
    assert!(!end(&first, Outcome::Told), "not its to end any more");
    assert!(end(&second, Outcome::Told));
    assert_eq!((take(), kept()), (None, None));
}

/// An agent may have the whole of `/mcp`: what the user stored is not there.
#[test]
fn no_mcp_door_lists_or_runs_what_is_stored() {
    let home = lamps();
    let _server = home.serve();
    let post = |method: &str, params: serde_json::Value| {
        let body = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": method,
            "params": params });
        let body = body.to_string();
        let request = format!(
            "POST /mcp\nContent-Type: application/json\n\
             Accept: application/json, text/event-stream\nContent-Length: {}",
            body.len()
        );
        let page = http(&home, &request, body.as_bytes());
        String::from_utf8(page.body).unwrap()
    };
    let listed = post("tools/list", serde_json::json!({}));
    assert!(listed.contains("\"ask_show\""), "{listed}");
    for name in [
        StoredSave::NAME,
        StoredList::NAME,
        StoredSend::NAME,
        StoredDrop::NAME,
        StoredDiscuss::NAME,
        DiscussionTake::NAME,
        DiscussionDrop::NAME,
    ] {
        assert!(!listed.contains(&format!("\"{name}\"")), "{name}");
        let ran = post(
            "tools/call",
            serde_json::json!({ "name": name, "arguments": {} }),
        );
        assert!(ran.to_lowercase().contains("unknown"), "{name}: {ran}");
    }
}

#[test]
fn a_backup_holds_what_is_stored_with_its_files() {
    let home = Home::new("");
    let server = home.serve();
    home.desk(&["ask", "--bead", "oil-1", "--title", "Go on?"]);
    let page = http(
        &home,
        &format!("POST {ATTACHED_PATH}?name=plan.txt\nContent-Length: 4"),
        b"plan",
    );
    let plan: Copied = serde_json::from_slice(&page.body).unwrap();
    let mut stored = answer("Q1", "");
    (stored.verdict, stored.options) = (Verdict::Accept, Vec::new());
    stored.attachments = vec![plan.clone()];
    home.call(&stored).unwrap();
    let place = tempfile::tempdir().unwrap();
    let folder = place.path().join("backup");
    home.desk(&["backup", folder.to_str().unwrap()]);
    drop(server);

    let other = Home::new("");
    other.desk(&["restore", folder.to_str().unwrap()]);
    let _other = other.serve();
    assert_eq!(
        listed(&other).stored[0].answer.attachments,
        std::slice::from_ref(&plan)
    );
    let file = format!("GET {ATTACHED_PATH}/{}?name=plan.txt", plan.hash);
    assert_eq!(http(&other, &file, b"").body, b"plan");
}
