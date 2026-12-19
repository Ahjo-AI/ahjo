//! The records through [`Store`], and the database's own refusals.

use std::path::Path;

use ahjo_desk_engine::{Ask, Desk, Draft, DraftAnswer, DraftChoice, End, Status, Store, Verdict};

fn desk(key: &str, prefix: &str) -> Desk {
    Desk {
        key: key.into(),
        name: key.into(),
        prefix: prefix.into(),
        first: 1,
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
                why: None,
            })
            .into(),
        ..Draft::default()
    }
}

fn pick(ask: &Ask, option: &str) -> DraftAnswer {
    DraftAnswer {
        round: ask.now.number,
        by: "Robin".into(),
        via: None,
        verdict: Verdict::Pick,
        options: vec![option.into()],
        comment: String::new(),
    }
}

#[test]
fn an_ask_reads_the_same_after_the_store_is_opened_again() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let first = store.post("lamps", draft("Which wood?"), None).unwrap();
    assert_eq!((first.id.as_str(), first.revision), ("L1", 1));
    let answered = store.answer("lamps", "L1", pick(&first, "Oak")).unwrap();
    assert_eq!(answered.now.status, Status::Answered);

    let mut next = draft("Which wood, sanded?");
    next.bead = None;
    let second = store.post("lamps", next, Some("L1")).unwrap();
    assert_eq!((second.now.number, second.now.status), (2, Status::Open));
    assert_eq!(second.bead, "lamps-1");
    assert_eq!(second.now.answer, None);
    assert_eq!(second.history, [answered.now]);

    // An answer to the round before says which one stands, and records nothing.
    let late = store
        .answer("lamps", "L1", pick(&first, "Ash"))
        .unwrap_err();
    assert_eq!(late.code, "old_round");
    assert!(late.message.contains("round 2"), "{late}");
    assert_eq!(store.ask("lamps", "L1").unwrap(), second);

    // A changed answer is a new record, and the newest one stands.
    store.answer("lamps", "L1", pick(&second, "Oak")).unwrap();
    store.answer("lamps", "L1", pick(&second, "Ash")).unwrap();
    let closed = store.end("lamps", "L1", End::Close).unwrap();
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
    let mut wrong = pick(&before, "Elm");
    assert!(store.answer("lamps", "L1", wrong.clone()).is_err());
    wrong.options.clear();
    assert!(store.answer("lamps", "L1", wrong).is_err());
    assert_eq!(store.list("lamps").unwrap(), [before]);
    assert_eq!(store.post("lamps", draft("Next"), None).unwrap().id, "L2");
    store.end("lamps", "L2", End::Withdraw).unwrap();
    assert!(store.end("lamps", "L2", End::Drop).is_err());
}

/// Whatever opens the file, such as a later version of this code with a
/// mistake in it, the records stay.
#[test]
fn the_database_refuses_to_change_or_delete_a_record() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let ask = store.post("lamps", draft("Which wood?"), None).unwrap();
    let kept = store.answer("lamps", "L1", pick(&ask, "Oak")).unwrap();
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
