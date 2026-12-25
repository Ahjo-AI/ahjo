//! What of an original is found, and what is left of it on the disk.

use std::fs;
use std::path::Path;

use ahjo_brain_engine::taking_out::{delete_files, empty_index, find};
use ahjo_brain_engine::{Brain, Document, Places};

const POLICY: &str =
    "inbox = \"inbox\"\n[kinds.note]\n[kinds.source]\nrecord = true\nsource = true\n";

fn places(root: &Path) -> Places {
    fs::create_dir_all(root.join("pages/inbox")).unwrap();
    fs::write(root.join("pages/brain.toml"), POLICY).unwrap();
    Places {
        pages: root.join("pages"),
        sources: root.join("sources"),
        index: root.join("index"),
        model: None,
        policy: String::new(),
    }
}

/// Stores `text`, and gives its hash.
fn stored(places: &Places, text: &str) -> String {
    ahjo_brain_engine::make_repository(&places.pages).unwrap();
    let brain = Brain::open(places).unwrap();
    let document = Document {
        title: "A letter".into(),
        text: text.into(),
        ..Document::default()
    };
    let hash = brain.ingest(&document).unwrap().1;
    brain.caught_up();
    hash
}

#[test]
fn a_page_that_says_two_things_of_its_file_or_does_not_read_stops_it() {
    let dir = tempfile::tempdir().unwrap();
    let places = places(dir.path());
    let hash = stored(&places, "The sextant is under the third floorboard.\n");
    let other = "0".repeat(64);
    let refused = |text: &str| {
        fs::write(places.pages.join("odd.md"), text).unwrap();
        let why = find(&places, "odd").unwrap_err().message;
        fs::remove_file(places.pages.join("odd.md")).unwrap();
        why
    };
    let page = |fields: &str| format!("---\nkind: source\n{fields}---\n# Odd\n");
    assert!(refused(&page(&format!("sha256: {other}\nblob: {hash}.md\n"))).contains("mend"));
    assert!(refused(&page("blob: ../../etc/passwd\n")).contains("names no file"));
    assert!(refused(&page("stored: url\n")).contains("names no original"));

    // Front matter that never closes names every hash in it.
    let open = format!("---\nkind: source\nnote {hash}\n");
    fs::write(places.pages.join("open.md"), open).unwrap();
    let stay = delete_files(&places, std::slice::from_ref(&hash)).unwrap();
    assert_eq!(stay[&hash].len(), 2, "{stay:?}");
    fs::write(places.pages.join("open.md"), [0xff, 0xfe]).unwrap();
    let why = find(&places, &hash).unwrap_err();
    assert_eq!(why.code, "unreadable_page", "{why:?}");
}

#[test]
fn what_programs_that_were_cut_off_left_of_the_same_bytes_goes_too() {
    let dir = tempfile::tempdir().unwrap();
    let places = places(dir.path());
    let text = "The sextant is under the third floorboard.\n";
    let hash = stored(&places, text);
    let store = places.sources.join("sha256");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(7200);
    for (name, bytes, is_old) in [
        (".adding-1", text, true),
        (".adding-2", "Something else.\n", true),
        (".adding-3", text, false),
    ] {
        fs::write(store.join(name), bytes).unwrap();
        let file = fs::File::options().write(true).open(store.join(name));
        if is_old {
            file.unwrap().set_modified(old).unwrap();
        }
    }
    for page in fs::read_dir(places.pages.join("inbox")).unwrap() {
        fs::remove_file(page.unwrap().path()).unwrap();
    }
    assert!(
        delete_files(&places, std::slice::from_ref(&hash))
            .unwrap()
            .is_empty()
    );
    assert_eq!(fs::read_dir(store.join(&hash[..2])).unwrap().count(), 0);
    let left = [1, 2, 3].map(|at| store.join(format!(".adding-{at}")).exists());
    assert_eq!(left, [false, true, true]);
}

#[test]
fn an_index_from_before_leaves_no_remains() {
    let dir = tempfile::tempdir().unwrap();
    let places = places(dir.path());
    let words = "the sextant is under the third floorboard ".repeat(2000);
    fs::create_dir_all(&places.index).unwrap();
    let file = places.index.join("words.sqlite");
    let old = rusqlite::Connection::open(&file).unwrap();
    old.execute_batch(
        "PRAGMA secure_delete = OFF; PRAGMA journal_mode = WAL; PRAGMA user_version = 5;
         CREATE TABLE left_over (text TEXT);",
    )
    .unwrap();
    old.execute("INSERT INTO left_over VALUES (?)", [&words])
        .unwrap();
    old.execute_batch("DELETE FROM left_over").unwrap();
    drop(old);
    let has = |file: &Path| {
        let bytes = fs::read(file).unwrap_or_default();
        (bytes.windows(41)).any(|some| some == &words.as_bytes()[..41])
    };
    assert!(has(&file));
    // The command waits until the server has made the index anew.
    assert!(
        find(&places, &"0".repeat(64))
            .unwrap_err()
            .message
            .contains("restart")
    );
    let brain = Brain::open(&places).unwrap();
    brain.caught_up();
    empty_index(&places, None).unwrap();
    for end in ["", "-wal"] {
        assert!(
            !has(&places.index.join(format!("words.sqlite{end}"))),
            "{end}"
        );
    }
}
