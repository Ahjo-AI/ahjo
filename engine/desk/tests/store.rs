//! The records through [`Store`], and the database's own refusals.

use std::collections::BTreeMap;
use std::path::Path;

use ahjo_desk_engine::{Desk, DraftAnswer, DraftComment, End, Seen, Store};
use ahjo_desk_model::{Ask, Draft, DraftChoice, Status, Verdict};

fn desk(key: &str, prefix: &str) -> Desk {
    Desk {
        key: key.into(),
        name: key.into(),
        prefix: prefix.into(),
        first: 1,
        jobs: None,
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
    }
}

const ANY: Seen = Seen {
    round: None,
    revision: None,
};

fn pick(option: &str) -> DraftAnswer {
    DraftAnswer {
        by: "Robin".into(),
        via: None,
        verdict: Verdict::Pick,
        options: vec![option.into()],
        comment: String::new(),
        answers: BTreeMap::new(),
    }
}

#[test]
fn an_ask_reads_the_same_after_the_store_is_opened_again() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let first = store.post("lamps", draft("Which wood?"), None).unwrap();
    assert_eq!((first.id.as_str(), first.revision), ("L1", 1));
    let answered = store
        .answer("lamps", "L1", saw(&first), pick("Oak"))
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
        .answer("lamps", "L1", saw(&first), pick("Ash"))
        .unwrap_err();
    assert_eq!(late.code, "old_round");
    assert!(late.message.contains("round 2"), "{late}");
    assert_eq!(store.ask("lamps", "L1").unwrap(), second);

    // A changed answer is a new record, and the newest one stands.
    store
        .answer("lamps", "L1", saw(&second), pick("Oak"))
        .unwrap();
    store
        .answer("lamps", "L1", saw(&second), pick("Ash"))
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
    let listed = store.list("boats").unwrap();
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
            .answer("lamps", "L1", saw(&before), wrong.clone())
            .is_err()
    );
    wrong.options.clear();
    assert!(store.answer("lamps", "L1", saw(&before), wrong).is_err());
    assert_eq!(store.list("lamps").unwrap(), [before]);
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
    let kept = store.answer("lamps", "L1", saw(&ask), pick("Oak")).unwrap();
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
    file.pragma_update(None, "user_version", 2).unwrap();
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
            .answer("lamps", "L1", saw(&first), marks.clone())
            .is_err()
    );
    let said = store
        .comment("lamps", "L1", ANY, says("Robin", true, " Soon. "))
        .unwrap();
    assert_eq!(said.now.status, Status::Open);
    let texts: Vec<&str> = said.now.comments.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(texts, ["Any news?", "Soon."]);
    store.answer("lamps", "L1", saw(&first), marks).unwrap();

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
    let before = store.list("lamps").unwrap();
    let wrong = ["L1".to_owned(), "L9".to_owned()];
    assert_eq!(
        store.take("lamps", &wrong, lead, None).unwrap_err().code,
        "unknown_ask"
    );
    assert_eq!(store.list("lamps").unwrap(), before);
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
