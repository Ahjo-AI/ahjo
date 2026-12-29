//! The records through [`Store`], and the database's own refusals.

use std::collections::BTreeMap;
use std::path::Path;

use ahjo_desk_engine::{
    About, Desk, DraftAnswer, DraftComment, End, Outcome, Seen, Store, Telling, page,
};
use ahjo_desk_model::{
    Ask, Draft, DraftChoice, DraftDoc, DraftQuestion, GrillAnswer, ReadBy, Status, Target, Verdict,
};

fn desk(key: &str, prefix: &str) -> Desk {
    Desk {
        key: key.into(),
        name: key.into(),
        prefix: prefix.into(),
        first: 1,
        jobs: None,
        tells_beads: true,
        tells_brain: true,
    }
}

fn open(folder: &Path) -> Store {
    Store::open(folder, vec![desk("lamps", "L"), desk("boats", "B")]).unwrap()
}

fn draft(title: &str) -> Draft {
    Draft {
        bead: Some("lamps-1".into()),
        title: Some(title.into()),
        options: ["Oak", "Ash"]
            .map(|name| DraftChoice {
                name: Some(name.into()),
                ..DraftChoice::default()
            })
            .into(),
        ..Draft::default()
    }
}

/// What whoever was shown `ask` had in front of them.
fn saw(ask: &Ask) -> Seen {
    round(ask.now.round)
}

fn round(round: i64) -> Seen {
    Seen {
        round: Some(round),
        revision: None,
        stored: 0,
    }
}

/// Nothing is being delivered anywhere.
fn all(_desk: &str, _bead: &str) -> bool {
    true
}

const ANY: Seen = Seen {
    round: None,
    revision: None,
    stored: 0,
};

fn pick(option: &str) -> DraftAnswer {
    DraftAnswer {
        by: "Robin".into(),
        via: None,
        verdict: Verdict::Pick,
        options: vec![option.into()],
        comment: String::new(),
        answers: BTreeMap::new(),
        attachments: Vec::new(),
    }
}

#[test]
fn an_ask_reads_the_same_after_the_store_is_opened_again() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let first = store.post("lamps", draft("Which wood?"), None).unwrap();
    assert_eq!((first.id.as_str(), first.revision), ("L1", 1));
    let answered = store
        .answer("lamps", "L1", saw(&first), pick("Oak"), None)
        .unwrap();
    assert_eq!(answered.now.status, Status::Answered);

    let mut next = draft("Which wood, sanded?");
    next.bead = None;
    let second = store.post("lamps", next, Some("L1")).unwrap();
    assert_eq!((second.now.round, second.now.status), (2, Status::Open));
    assert_eq!(second.bead, "lamps-1");
    assert_eq!(second.now.answer, None);
    assert_eq!(second.history, [answered.now]);

    // An answer to the round before says which one stands, and records nothing.
    let late = store
        .answer("lamps", "L1", saw(&first), pick("Ash"), None)
        .unwrap_err();
    assert_eq!(late.code, "old_round");
    assert!(late.message.contains("round 2"), "{late}");
    assert_eq!(store.ask("lamps", "L1").unwrap(), second);

    // A changed answer is a new record, and the newest one stands.
    store
        .answer("lamps", "L1", saw(&second), pick("Oak"), None)
        .unwrap();
    store
        .answer("lamps", "L1", saw(&second), pick("Ash"), None)
        .unwrap();
    let closed = store.end("lamps", "L1", ANY, End::Close).unwrap();
    assert_eq!(closed.now.status, Status::Closed);
    assert_eq!(closed.now.answer.as_ref().unwrap().options, ["Ash"]);
    assert_eq!(closed.revision, 6);

    drop(store);
    assert_eq!(open(dir.path()).ask("lamps", "L1").unwrap(), closed);
}

#[test]
fn each_desk_numbers_its_own_asks() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    store.post("lamps", draft("One"), None).unwrap();
    let boat = store.post("boats", draft("Two"), None).unwrap();
    assert_eq!((boat.id.as_str(), boat.revision), ("B1", 1));
    let listed = store.list("boats").unwrap().0;
    assert_eq!(listed, [boat]);
    assert_eq!(store.ask("boats", "L1").unwrap_err().code, "bad_id");
    assert_eq!(store.ask("boats", "B2").unwrap_err().code, "unknown_ask");
    assert_eq!(store.ask("trains", "B1").unwrap_err().code, "unknown_desk");
    drop(store);

    // A prefix is its desk's for good, also once the config forgets it.
    for desks in [vec![desk("boats", "S")], vec![desk("ships", "B")]] {
        let refused = Store::open(dir.path(), desks).err().unwrap();
        assert_eq!(refused.code, "bad_config");
        assert!(refused.message.contains("boats"), "{refused}");
    }
}

#[test]
fn a_refused_write_leaves_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let before = store.post("lamps", draft("Kept"), None).unwrap();
    let mut twice = draft("Refused");
    twice.options[1].name = Some("Oak".into());
    assert_eq!(
        store.post("lamps", twice, None).unwrap_err().message,
        "Option names must be unique"
    );
    let mut wrong = pick("Elm");
    assert!(
        store
            .answer("lamps", "L1", saw(&before), wrong.clone(), None)
            .is_err()
    );
    wrong.options.clear();
    assert!(
        store
            .answer("lamps", "L1", saw(&before), wrong, None)
            .is_err()
    );
    assert_eq!(store.list("lamps").unwrap().0, [before]);
    assert_eq!(store.post("lamps", draft("Next"), None).unwrap().id, "L2");
    store.end("lamps", "L2", ANY, End::Withdraw).unwrap();
    assert!(
        store
            .end("lamps", "L2", ANY, End::Drop(String::new()))
            .is_err()
    );
}

/// Whatever opens the file, such as a later version of this code with a
/// mistake in it, the records stay.
#[test]
fn the_database_refuses_to_change_or_delete_a_record() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let ask = store.post("lamps", draft("Which wood?"), None).unwrap();
    let kept = store
        .answer("lamps", "L1", saw(&ask), pick("Oak"), None)
        .unwrap();
    let other = rusqlite::Connection::open(dir.path().join("desk.sqlite")).unwrap();
    for change in [
        "UPDATE record SET content = '{}'",
        "DELETE FROM record",
        "UPDATE ask SET bead = 'other-1'",
        "DELETE FROM ask",
        "INSERT OR REPLACE INTO ask (desk, number, bead) VALUES (1, 1, 'other-1')",
        "INSERT OR REPLACE INTO ask (id, desk, number, bead) VALUES (1, 1, 9, 'other-1')",
        "INSERT OR REPLACE INTO record SELECT desk, change, ask, round, kind, at, '{}' FROM record",
        "INSERT OR REPLACE INTO record (rowid, desk, change, ask, round, kind, at, content) \
         VALUES (1, 1, 99, 1, 9, 'closed', '', '{}')",
        "INSERT OR REPLACE INTO record VALUES (1, 99, 1, 1, 'posted', '', '{}')",
    ] {
        let refused = other.execute(change, []).unwrap_err().to_string();
        assert!(refused.contains(" is never "), "{change}: {refused}");
    }
    assert_eq!(store.ask("lamps", "L1").unwrap(), kept);
}

#[test]
fn records_of_a_newer_version_are_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    drop(open(dir.path()));
    let file = rusqlite::Connection::open(dir.path().join("desk.sqlite")).unwrap();
    file.pragma_update(None, "user_version", 3).unwrap();
    let refused = Store::open(dir.path(), Vec::new()).err().unwrap();
    assert_eq!(refused.code, "newer_data");
}

fn says(author: &str, is_user: bool, text: &str) -> DraftComment {
    DraftComment {
        author: author.into(),
        is_user,
        session: None,
        text: text.into(),
    }
}

#[test]
fn what_is_said_under_a_round_stays_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let first = store.post("lamps", draft("Which wood?"), None).unwrap();
    // Words alone are an answer only once the user has some.
    let mut marks = pick("Oak");
    (marks.verdict, marks.options) = (Verdict::Marks, Vec::new());
    store
        .comment("lamps", "L1", ANY, says("lamps-lead", false, "Any news?"))
        .unwrap();
    assert!(
        store
            .answer("lamps", "L1", saw(&first), marks.clone(), None)
            .is_err()
    );
    let said = store
        .comment("lamps", "L1", ANY, says("Robin", true, " Soon. "))
        .unwrap();
    assert_eq!(said.now.status, Status::Open);
    let texts: Vec<&str> = said.now.comments.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(texts, ["Any news?", "Soon."]);
    store
        .answer("lamps", "L1", saw(&first), marks, None)
        .unwrap();

    let next = store
        .post("lamps", draft("Which ash?"), Some("L1"))
        .unwrap();
    assert!(next.now.comments.is_empty());
    assert_eq!(next.history[0].comments, said.now.comments);
    let late = says("Robin", true, "Late");
    assert_eq!(
        store
            .comment("lamps", "L1", round(1), late)
            .unwrap_err()
            .code,
        "old_round"
    );
    assert_eq!(
        store
            .end("lamps", "L1", round(1), End::Close)
            .unwrap_err()
            .code,
        "old_round"
    );
    assert!(
        store
            .comment("lamps", "L1", ANY, says("Robin", true, " "))
            .is_err()
    );
    let why = End::Drop(" Not needed now ".into());
    let dropped = store.end("lamps", "L1", ANY, why).unwrap();
    assert_eq!(
        dropped.now.dropped.as_ref().unwrap().comment,
        "Not needed now"
    );
    assert_eq!(dropped.now.answer, None);
    assert_eq!(store.ask("lamps", "L1").unwrap(), dropped);
    let closed = store.end("lamps", "L1", ANY, End::Close).unwrap();
    assert_eq!(closed.now.status, Status::Closed);
}

#[test]
fn asks_are_taken_all_or_none_and_the_next_round_keeps_who_took_them() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    for title in ["One", "Two"] {
        store.post("lamps", draft(title), None).unwrap();
    }
    let lead = "lamps-lead-2";
    let before = store.list("lamps").unwrap().0;
    let wrong = ["L1".to_owned(), "L9".to_owned()];
    assert_eq!(
        store.take("lamps", &wrong, lead, None).unwrap_err().code,
        "unknown_ask"
    );
    assert_eq!(store.list("lamps").unwrap().0, before);
    let taken = store
        .take("lamps", &["L1".into(), "L2".into()], lead, None)
        .unwrap();
    assert!(
        taken
            .iter()
            .all(|ask| ask.now.posted.session.as_deref() == Some(lead))
    );
    let next = store.post("lamps", draft("Again"), Some("L1")).unwrap();
    assert_eq!(next.now.posted.session.as_deref(), Some(lead));
}

#[test]
fn each_reader_is_told_of_every_change_once_it_has_seen_the_ones_before() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let told = |reader: &str| {
        let (asks, upto) = store.inbox("lamps", reader).unwrap();
        (asks.into_iter().map(|ask| ask.id).collect::<Vec<_>>(), upto)
    };
    for title in ["One", "Two"] {
        store.post("lamps", draft(title), None).unwrap();
    }
    assert_eq!(told("lead"), (vec!["L1".into(), "L2".into()], 2));
    // Not marked: told again. What comes before the mark is not lost by it.
    store
        .comment("lamps", "L1", ANY, says("Robin", true, "Hm"))
        .unwrap();
    store.seen("lamps", "lead", 2).unwrap();
    assert_eq!(told("lead"), (vec!["L1".into()], 3));
    store.seen("lamps", "lead", 99).unwrap();
    store.seen("lamps", "lead", 1).unwrap();
    assert_eq!(told("lead"), (vec![], 3));
    store
        .comment("lamps", "L2", ANY, says("Robin", true, "Oh"))
        .unwrap();
    assert_eq!(told("lead"), (vec!["L2".into()], 4));
    assert_eq!(told("other"), (vec!["L1".into(), "L2".into()], 4));
    assert_eq!(store.inbox("boats", "lead").unwrap(), (vec![], 0));
}

#[test]
fn rounds_posted_at_once_to_one_ask_are_all_kept() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    store.post("lamps", draft("0"), None).unwrap();
    std::thread::scope(|scope| {
        for title in 1..=8 {
            let store = &store;
            scope.spawn(move || {
                let next = draft(&title.to_string());
                store.post("lamps", next, Some("L1")).unwrap();
            });
        }
    });
    let ask = store.ask("lamps", "L1").unwrap();
    let mut titles: Vec<&str> = ask.rounds().map(|r| r.posted.title.as_str()).collect();
    titles.sort_unstable();
    assert_eq!(titles, ["0", "1", "2", "3", "4", "5", "6", "7", "8"]);
    let numbers: Vec<i64> = ask.rounds().map(|r| r.round).collect();
    assert_eq!(numbers, [9, 8, 7, 6, 5, 4, 3, 2, 1]);
}

#[test]
fn what_cannot_be_delivered_waits_longer_each_time_and_is_then_parked() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    store.post("lamps", draft("One"), None).unwrap();
    store.post("boats", draft("Two"), None).unwrap();
    let mut now = 1_000;
    let mut waits = Vec::new();
    while let Some(it) = store.due(Target::Bead, now, all).unwrap() {
        match it.desk.as_str() {
            "boats" => store.delivered(&it).unwrap(),
            _ => {
                store.put_off(&it, now, "bd is away").unwrap();
                assert!(store.due(Target::Brain, i64::MAX, all).unwrap().is_none());
                // The other desk's is not held up by it.
                if let Some(other) = store.due(Target::Bead, now, all).unwrap() {
                    assert_eq!(other.desk, "boats");
                    store.delivered(&other).unwrap();
                }
                let Some(due) = store.next_due(Target::Bead, now).unwrap() else {
                    break;
                };
                assert!(store.due(Target::Bead, due - 1, all).unwrap().is_none());
                waits.push((due - now) / 1_000);
                now = due;
            }
        }
    }
    assert_eq!(waits, [10, 60, 300, 1_800, 7_200, 21_600]);
    drop(store);

    let store = open(dir.path());
    assert!(store.due(Target::Bead, i64::MAX, all).unwrap().is_none());
    let left = store.undelivered(Some("lamps")).unwrap();
    assert_eq!(left.len(), 1);
    assert!(left[0].parked && left[0].tries == 7, "{left:?}");
    assert_eq!(left[0].to_string(), "L1 to its Bead lamps-1: bd is away");
    assert!(store.undelivered(Some("boats")).unwrap().is_empty());
    store.retry("boats", &[]).unwrap();
    assert!(store.due(Target::Bead, now, all).unwrap().is_none());
    store.retry("lamps", &["L1".into()]).unwrap();
    assert!(store.due(Target::Bead, now, all).unwrap().is_some());
    assert_eq!(store.give_up("lamps", &["L1".into()]).unwrap(), 1);
    assert!(store.undelivered(None).unwrap().is_empty());
}

#[test]
fn an_ask_waits_for_the_user_on_its_bead_until_every_one_there_is_answered() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    store.post("lamps", draft("One"), None).unwrap();
    store.post("boats", draft("Two"), None).unwrap();
    let is_waited_for = || store.is_waited_for("lamps-1").unwrap();
    store.answer("lamps", "L1", ANY, pick("Oak"), None).unwrap();
    assert!(is_waited_for());
    let last = store.last_answer().unwrap();
    store.end("boats", "B1", ANY, End::Withdraw).unwrap();
    assert!(!is_waited_for());
    assert_eq!(store.last_answer().unwrap(), last);
    // Of a desk that is no longer configured nothing is due, nor waited for.
    drop(store);
    let store = Store::open(dir.path(), vec![desk("boats", "B")]).unwrap();
    while let Some(it) = store.due(Target::Bead, i64::MAX, all).unwrap() {
        assert_eq!(it.desk, "boats");
        store.delivered(&it).unwrap();
    }
    // What that desk still had to tell is said, not lost.
    let left = store.undelivered(None).unwrap();
    assert!(left.iter().all(|it| it.parked && it.id == "L1"), "{left:?}");
    assert!(left[0].why.contains("lamps is not in the settings"));
    assert_eq!(left.len(), 3);
}

#[test]
fn a_page_asked_for_again_while_one_is_written_is_still_to_be_written() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    store.post("lamps", draft("One"), None).unwrap();
    store.answer("lamps", "L1", ANY, pick("Oak"), None).unwrap();
    let going = store.due(Target::Brain, 1, all).unwrap().unwrap();
    assert_eq!(store.record_again("lamps", &[]).unwrap(), ["L1"]);
    store.delivered(&going).unwrap();
    // Nor does a try that began before one was asked for count as that one.
    let going = store.due(Target::Brain, 1, all).unwrap().unwrap();
    store.retry("lamps", &[]).unwrap();
    store.put_off(&going, 1, "away").unwrap();
    assert!(store.due(Target::Brain, 1, all).unwrap().is_some());
    assert!(
        store
            .due(Target::Brain, 1, |desk, _| desk != "lamps")
            .unwrap()
            .is_none()
    );
}

/// Only `pick` carries options: with another verdict they would be kept and
/// told nobody.
#[test]
fn options_go_with_pick_alone() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let ask = store.post("lamps", draft("Which wood?"), None).unwrap();
    for verdict in [
        Verdict::Accept,
        Verdict::SendBack,
        Verdict::Reject,
        Verdict::Acknowledge,
        Verdict::Marks,
        Verdict::Elsewhere,
    ] {
        let mut answer = pick("Oak");
        (answer.verdict, answer.comment) = (verdict, "Because".into());
        let refused = store.answer("lamps", "L1", saw(&ask), answer, None);
        assert!(
            refused.unwrap_err().message.contains("option"),
            "{verdict:?}"
        );
    }
    let mut grill = draft("Woods");
    grill.options = Vec::new();
    grill.questions = vec![question("Which?")];
    let ask = store.post("lamps", grill, None).unwrap();
    let mut answer = pick("Oak");
    (answer.verdict, answer.comment) = (Verdict::Grill, "Neither".into());
    let refused = store.answer("lamps", "L2", saw(&ask), answer, None);
    refused.unwrap_err();
}

fn question(title: &str) -> DraftQuestion {
    DraftQuestion {
        title: Some(title.into()),
        options: draft("").options,
        ..DraftQuestion::default()
    }
}

fn about() -> About {
    About {
        project: "Lamps".into(),
        user: "Robin".into(),
        facets: Vec::new(),
        fields: BTreeMap::new(),
    }
}

/// Wherever an answer given in a chat is told, the chat is named with it:
/// in a list, by each question, and in the round that follows it up.
#[test]
fn what_was_said_in_a_chat_is_never_told_without_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let grill = || Draft {
        bead: Some("lamps-1".into()),
        title: Some("Woods".into()),
        questions: vec![question("Which?")],
        ..Draft::default()
    };
    let ask = store.post("lamps", grill(), None).unwrap();
    let id = ask.now.posted.questions[0].id.clone();
    let given = GrillAnswer {
        pick: Some("Oak".into()),
        ..GrillAnswer::default()
    };
    let answer = DraftAnswer {
        via: Some("ChatGPT".into()),
        verdict: Verdict::Grill,
        options: Vec::new(),
        answers: BTreeMap::from([(id, given)]),
        ..pick("")
    };
    let answered = store
        .answer("lamps", "L1", saw(&ask), answer, None)
        .unwrap();
    let line = answered.line().says;
    assert!(line.ends_with("(on ChatGPT)"), "{line}");
    let next = Draft {
        bead: None,
        ..grill()
    };
    let next = store.post("lamps", next, Some("L1")).unwrap();
    let told = [
        answered.text(&answered.now, ReadBy::CommandLine),
        next.text(&next.now, ReadBy::Chat),
        page(&answered, &about()).unwrap(),
    ];
    for text in told {
        let lines = text
            .lines()
            .filter(|line| line.contains("picked B. Oak") || line.contains("picked A. Oak"));
        let lines: Vec<&str> = lines.collect();
        assert!(!lines.is_empty(), "{text}");
        for line in lines {
            assert!(line.contains("(on ChatGPT)"), "{line}");
        }
    }
}

/// An answer without a verdict is what the user said: a chat's or an
/// agent's comment under it is told as no part of it.
#[test]
fn others_comments_are_no_part_of_the_answer() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let first = store.post("lamps", draft("Which wood?"), None).unwrap();
    let mut words = pick("Oak");
    (words.verdict, words.options) = (Verdict::Marks, Vec::new());
    words.comment = "Neither".into();
    let answered = store
        .answer("lamps", "L1", saw(&first), words, None)
        .unwrap();
    let after = "Robin's own words and comments are the answer";
    let others = "what others said is no part of it";
    let told = |ask: &Ask| {
        [
            ask.text(&ask.now, ReadBy::CommandLine),
            page(ask, &about()).unwrap(),
        ]
    };
    for text in told(&answered) {
        assert!(text.contains(after) && !text.contains(others), "{text}");
    }
    let said = says("Grok", false, "Oak, surely");
    let commented = store.comment("lamps", "L1", ANY, said).unwrap();
    for text in told(&commented) {
        assert!(text.contains(after) && text.contains(others), "{text}");
    }
}

/// An answer given in a chat or on the browser page waits for one Desk app
/// to tell the session that asked; one a Desk app sends, or an agent records
/// in a terminal, is told by whoever did (ahjo-gno1).
#[test]
fn an_answer_given_elsewhere_is_taken_to_be_told_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let asked = |session: Option<&str>| Draft {
        session: session.map(str::to_owned),
        ..draft("Which wood?")
    };
    let on = |via: Option<&str>| DraftAnswer {
        via: via.map(str::to_owned),
        ..pick("Oak")
    };
    let cases = [
        (Some("lamp-maker"), Some("the browser page"), true),
        (Some("lamp-maker"), Some("ChatGPT"), true),
        (Some("lamp-maker"), None, false),
        (
            Some("lamp-maker"),
            Some(ahjo_desk_model::COMMAND_LINE),
            false,
        ),
        (None, Some("ChatGPT"), false),
    ];
    let mut waits = Vec::new();
    for (session, via, is_told) in cases {
        let ask = store.post("lamps", asked(session), None).unwrap();
        (store.answer("lamps", &ask.id, saw(&ask), on(via), None)).unwrap();
        waits.extend(is_told.then_some(ask.id));
    }
    let untold = |store: &Store| -> Vec<String> {
        let asks = store.untold("lamps", 1_000).unwrap();
        asks.into_iter().map(|it| it.ask.id).collect()
    };
    assert_eq!(untold(&store), waits);
    // It is no delivery of the server's, or given up as one: each ask has as
    // many of those, whoever is to tell its session.
    let theirs = store.undelivered(None).unwrap();
    let of = |id: &str| theirs.iter().filter(|it| it.id == id).count();
    for id in ["L1", "L2", "L3", "L4", "L5"] {
        assert_eq!(of(id), of("L3"), "{id}: {theirs:?}");
    }
    store.give_up("lamps", &waits).unwrap();
    drop(store);

    let store = open(dir.path());
    assert_eq!(untold(&store), waits, "kept");
    let take = |round| {
        store
            .take_telling("lamps", "L1", round, None, 1_000)
            .unwrap()
    };
    assert!(take(2).is_none(), "no such round");
    // Another answer took the first one's place before it was told.
    let first = store.ask("lamps", "L1").unwrap();
    let other = DraftAnswer {
        comment: "Ash after all".into(),
        ..on(Some("ChatGPT"))
    };
    store
        .answer("lamps", "L1", saw(&first), other, None)
        .unwrap();
    let (taken, claim) = take(1).expect("to be told");
    assert_eq!(taken.now.answer.unwrap().comment, "Ash after all");
    assert!(take(1).is_none(), "once");
    let end = store.end_telling("lamps", "L1", &claim, Outcome::Told, "");
    assert!(end.unwrap());
    // The agent has asked again: it has read the answer.
    let mut next = asked(Some("lamp-maker"));
    next.bead = None;
    store.post("lamps", next, Some("L2")).unwrap();
    assert!(untold(&store).is_empty());
}

/// An app that ends while it tells a session leaves the telling to the user,
/// as the session may have heard; one that knows it has not leaves it to any
/// app (ahjo-5rhb).
#[test]
fn a_telling_is_kept_until_its_app_says_what_came_of_it() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let asked = Draft {
        session: Some("lamp-maker".into()),
        ..draft("Which wood?")
    };
    let ask = store.post("lamps", asked, None).unwrap();
    let send = |store: &Store, option: &str, to_tell| {
        let seen = saw(&store.ask("lamps", "L1").unwrap());
        let answer = pick(option);
        (store.answer_to_tell("lamps", &ask.id, seen, answer, None, to_tell)).unwrap();
    };
    let is = |store: &Store, now| {
        let kept = store.untold("lamps", now).unwrap();
        kept.first().map(|it| (it.telling, it.why.clone()))
    };
    let take = |store: &Store, again: Option<&str>, now| {
        let taken = store.take_telling("lamps", "L1", 1, again, now);
        taken.unwrap().map(|(_, claim)| claim)
    };
    let end = |store: &Store, claim: &str, outcome, why| {
        store
            .end_telling("lamps", "L1", claim, outcome, why)
            .unwrap()
    };
    let known = |telling| Some((telling, String::new()));
    let (start, over) = (1_000, 10_000_000);

    send(&store, "Oak", false);
    assert_eq!(is(&store, start), None, "its app tells nobody");
    send(&store, "Oak", true);
    assert_eq!(is(&store, start), known(Telling::Free));

    let first = take(&store, None, start).expect("free");
    assert_eq!(take(&store, None, start), None, "another app has it");
    assert_eq!(
        take(&store, Some(&first), start),
        None,
        "nor again meanwhile"
    );
    assert_eq!(is(&store, start), known(Telling::Held));
    assert!(end(&store, &first, Outcome::NotSent, ""));
    assert_eq!(is(&store, start), known(Telling::Free));

    // The app ended, and the server started anew.
    let second = take(&store, None, start).expect("free again");
    drop(store);
    let store = open(dir.path());
    assert_eq!(is(&store, start), known(Telling::Held));
    assert_eq!(is(&store, over), known(Telling::Unsure));
    assert_eq!(take(&store, None, over), None, "nobody by itself");
    assert!(!end(&store, &first, Outcome::Told, ""), "an old claim");

    // The user said so.
    assert_eq!(take(&store, Some(&first), over), None, "of an older doubt");
    let third = take(&store, Some(&second), over).expect("again");
    assert!(!end(&store, &second, Outcome::NotSent, ""));
    assert_eq!(is(&store, over), known(Telling::Held));
    assert!(end(&store, &third, Outcome::Unsure, "no Enter"));
    let unsure = Some((Telling::Unsure, "no Enter".to_owned()));
    assert_eq!(is(&store, over), unsure);
    // His word for the second is spent: what the third did, he has not heard.
    assert_eq!(take(&store, Some(&second), over), None);
    assert_eq!(store.untold("lamps", over).unwrap()[0].claim, third);

    // The word of the last one who took it counts late too, but not for an
    // answer that took the place of the one it told.
    send(&store, "Ash", true);
    assert!(!end(&store, &third, Outcome::Told, ""));
    assert_eq!(is(&store, over), known(Telling::Free));
    let last = take(&store, None, start).unwrap();
    assert_eq!(is(&store, over), known(Telling::Unsure));
    assert!(end(&store, &last, Outcome::Told, ""));
    assert_eq!(is(&store, over), None);
}

/// The user's desks were made before answers could be stored.
#[test]
fn records_of_the_first_version_are_kept_and_take_stored_answers() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let ask = store.post("lamps", draft("Which wood?"), None).unwrap();
    drop(store);
    let file = rusqlite::Connection::open(dir.path().join("desk.sqlite")).unwrap();
    file.execute_batch(
        "DROP TABLE bundle_round; DROP TABLE bundle; DROP TABLE answer; PRAGMA user_version = 1;",
    )
    .unwrap();
    drop(file);
    let store = open(dir.path());
    assert_eq!(store.ask("lamps", "L1").unwrap(), ask);
    let stored = store.store_answer("lamps", "L1", saw(&ask), pick("Oak"), Vec::new());
    assert_eq!(stored.unwrap().answer.options, ["Oak"]);
}

/// A mark on the ask is for its agent to see, so none is there of an answer
/// that is not.
#[test]
fn an_answer_and_its_marks_are_recorded_together_or_not_at_all() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let mut asked = draft("Which wood?");
    asked.doc = Some(DraftDoc {
        name: Some("wood.md".into()),
        text: Some("The gate is oak.".into()),
        ..DraftDoc::default()
    });
    let ask = store.post("lamps", asked, None).unwrap();
    let marks = || {
        let mark = serde_json::json!({"id": "a", "kind": "note", "start": 4, "end": 8,
            "quote": "gate", "text": "Too dark"});
        vec![serde_json::from_value(mark).unwrap()]
    };
    let words = |comment: &str| DraftAnswer {
        verdict: Verdict::SendBack,
        options: Vec::new(),
        comment: comment.into(),
        ..pick("Oak")
    };
    let seen = |stored| Seen {
        stored,
        ..saw(&ask)
    };
    // Stored, nothing is on the ask.
    let second = "Lighter still";
    let first = store.store_answer("lamps", "L1", seen(0), words("Lighter"), marks());
    let first = first.unwrap().change;
    let held = store.store_answer("lamps", "L1", seen(first), words(second), marks());
    let held = held.unwrap().change;
    assert_eq!(store.ask("lamps", "L1").unwrap(), ask);

    let refused = store.answer("lamps", "L1", seen(first), words("Mine"), Some(marks()));
    assert_eq!(refused.unwrap_err().code, "stored_changed");
    let picks = store.answer("lamps", "L1", seen(held), pick("Tin"), Some(marks()));
    assert_eq!(picks.unwrap_err().code, "bad_ask");
    assert_eq!(store.ask("lamps", "L1").unwrap(), ask);

    // So with the stored ones: L2's has a new round.
    let two = store.post("lamps", draft("Which wick?"), None).unwrap();
    let wick = store.store_answer("lamps", "L2", saw(&two), pick("Oak"), Vec::new());
    let next = store
        .post("lamps", draft("Which ash?"), Some("L2"))
        .unwrap();
    let of = |id: &str, change| ahjo_desk_model::StoredRef {
        desk: "lamps".into(),
        id: id.into(),
        change,
    };
    let both = [of("L1", held), of("L2", wick.unwrap().change)];
    let done = store.send_stored(&both, None, false).unwrap();
    assert_eq!((done.sent.len(), done.refused.len()), (1, 1));
    assert_eq!(store.ask("lamps", "L2").unwrap(), next);
    let now = store.ask("lamps", "L1").unwrap().now;
    assert_eq!(now.marks.len(), 1);
    assert_eq!(now.answer.unwrap().comment, second);
}

#[test]
fn a_stored_answer_is_overwritten_and_goes_when_its_ask_is_answered_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let ask = store.post("lamps", draft("Which wood?"), None).unwrap();
    let put = |option: &str, stored: i64| {
        let seen = Seen {
            stored,
            ..saw(&ask)
        };
        store.store_answer("lamps", "L1", seen, pick(option), Vec::new())
    };
    let first = put("Oak", 0).unwrap();
    // Pressed again when only the word of it was lost.
    assert_eq!(put("Oak", 0).unwrap(), first);
    let second = put("Ash", first.change).unwrap();
    // Whoever has not seen the second neither overwrites it nor sends in its
    // place.
    for seen in [0, first.change] {
        assert_eq!(put("Oak", seen).unwrap_err().code, "stored_changed");
        let seen = Seen {
            stored: seen,
            ..saw(&ask)
        };
        let refused = store
            .answer("lamps", "L1", seen, pick("Oak"), None)
            .unwrap_err();
        assert_eq!(refused.code, "stored_changed");
    }
    assert_eq!(
        store.stored("lamps").unwrap(),
        std::slice::from_ref(&second)
    );
    // Who had the first in front of them sends neither.
    let of = |it: &ahjo_desk_model::Stored| ahjo_desk_model::StoredRef {
        desk: it.desk.clone(),
        id: it.id.clone(),
        change: it.change,
    };
    let done = store.send_stored(&[of(&first)], None, false).unwrap();
    assert_eq!((done.sent.len(), done.refused.len()), (0, 1));
    assert_eq!(store.change("lamps").unwrap(), ask.revision);

    let seen = Seen {
        stored: second.change,
        ..saw(&ask)
    };
    store
        .answer("lamps", "L1", seen, pick("Oak"), None)
        .unwrap();
    assert!(store.stored("lamps").unwrap().is_empty());
    let done = store.send_stored(&[of(&second)], None, false).unwrap();
    assert_eq!((done.sent.len(), done.refused.len()), (0, 0));
    let refused = store.store_answer("lamps", "L1", saw(&ask), pick("Oak"), Vec::new());
    assert_eq!(refused.unwrap_err().code, "not_open");
}

/// What was stored on a round that is over stays, also when the ask ends.
#[test]
fn a_stored_answer_outlives_its_round_and_its_ask() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let ask = store.post("lamps", draft("Which wood?"), None).unwrap();
    let mut words = pick("Oak");
    words.comment = "It lasts".into();
    store
        .store_answer("lamps", "L1", saw(&ask), words, Vec::new())
        .unwrap();
    let mut next = draft("Which wood, sanded?");
    next.bead = None;
    store.post("lamps", next, Some("L1")).unwrap();
    let why = |store: &Store| {
        let stored = store.stored("lamps").unwrap();
        assert_eq!(
            (stored[0].round, &*stored[0].answer.comment),
            (1, "It lasts")
        );
        stored[0].refused.clone().unwrap()
    };
    assert!(why(&store).contains("new round, 2"));
    store.end("lamps", "L1", ANY, End::Withdraw).unwrap();
    assert!(why(&store).contains("withdrawn"));
    assert_eq!(why(&open(dir.path())), why(&store));
}

/// An ask that came from the program before Ahjo Desk is one record, with its
/// rounds as they were. Its numbers and changes go on from there.
#[test]
fn an_ask_from_the_program_before_reads_and_goes_on() {
    let folder = tempfile::tempdir().unwrap();
    drop(open(folder.path()));
    let old = |round: i64, status: &str| {
        serde_json::json!({
            "round": round, "status": status, "kind": "look", "title": format!("Take {round}"),
            "question": "Lit?", "recommend": "", "project": "", "asked_by": "kim", "media": [],
            "options": [], "comments": [], "marks": [], "answer": null,
            "created_at": "2026-01-02T03:04:00.000+00:00",
            "updated_at": "2026-01-02T03:04:00.000+00:00",
        })
    };
    let came = serde_json::json!({
        "rounds": [old(1, "answered"), old(2, "open")], "files": {}, "was": {"mood": "calm"},
    });
    let db = rusqlite::Connection::open(folder.path().join("desk.sqlite")).unwrap();
    let lamps = "SELECT id FROM desk WHERE key = 'lamps'";
    let lamps: i64 = db.query_row(lamps, [], |row| row.get(0)).unwrap();
    db.execute(
        "INSERT INTO imported (desk, source, next, change, rest) VALUES (?1, '', 12, 14, '{}')",
        [lamps],
    )
    .unwrap();
    db.execute(
        "INSERT INTO ask (desk, number, bead) VALUES (?1, 5, 'lamps-1')",
        [lamps],
    )
    .unwrap();
    db.execute(
        "INSERT INTO record (desk, change, ask, round, kind, at, content) \
         SELECT desk, 7, id, 2, 'imported', '2026-01-02T03:04:00.000+00:00', ?1 FROM ask",
        [came.to_string()],
    )
    .unwrap();
    drop(db);

    let store = open(folder.path());
    let ask = store.ask("lamps", "L5").unwrap();
    assert_eq!((&*ask.now.posted.title, ask.history.len()), ("Take 2", 1));
    assert_eq!(ask.revision, 7);
    let next = store.post("lamps", draft("Next?"), None).unwrap();
    assert_eq!((&*next.id, next.revision), ("L12", 15));
}
