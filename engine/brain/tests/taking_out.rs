//! What of an original is found, and what is left of it on the disk.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use ahjo_brain_engine::taking_out::{Original, Why, delete_files, empty_index, find};
use ahjo_brain_engine::{Brain, Document, Places, Search};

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

/// An original with no page and no files.
fn nothing() -> Original {
    Original {
        name: "nothing".into(),
        page: None,
        hashes: Vec::new(),
        quoted: Vec::new(),
        uncompared: Vec::new(),
        origin: String::new(),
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
    empty_index(&places, &nothing(), &BTreeMap::new()).unwrap();
    for end in ["", "-wal"] {
        assert!(
            !has(&places.index.join(format!("words.sqlite{end}"))),
            "{end}"
        );
    }
}

fn ingested(brain: &Brain, text: &str) -> (String, String) {
    let document = Document {
        title: "A letter".into(),
        text: text.into(),
        ..Document::default()
    };
    let (written, hash) = brain.ingest(&document).unwrap();
    (written.path, hash)
}

fn finds(brain: &Brain, word: &str) -> usize {
    brain.caught_up();
    let asked = Search {
        words: word.into(),
        ..Search::default()
    };
    brain.search(&asked).unwrap().found.len()
}

/// Far more text than the page says of its file, so that the word is only in
/// the file.
fn long(word: &str) -> String {
    format!("{}{word}\n", "The tide comes in twice a day. ".repeat(400))
}

#[test]
fn a_page_that_came_while_its_file_was_aside_is_found_by_the_words_of_it() {
    let dir = tempfile::tempdir().unwrap();
    let places = places(dir.path());
    ahjo_brain_engine::make_repository(&places.pages).unwrap();
    let brain = Brain::open(&places).unwrap();
    let (path, hash) = ingested(&brain, &long("floorboard"));
    assert_eq!(finds(&brain, "floorboard"), 1);
    // As a run finds it that was cut off once the file was aside.
    let page = fs::read(places.pages.join(&path)).unwrap();
    fs::remove_file(places.pages.join(&path)).unwrap();
    let shelf = places.sources.join("sha256").join(&hash[..2]);
    let aside = shelf.join(format!(".taking-out-{hash}.md"));
    fs::rename(shelf.join(format!("{hash}.md")), aside).unwrap();
    assert_eq!(finds(&brain, "floorboard"), 0);
    fs::write(places.pages.join(&path), page).unwrap();
    // One written just now would be read again without being asked.
    let hour = std::time::Duration::from_secs(3600);
    (fs::File::options()
        .write(true)
        .open(places.pages.join(&path))
        .unwrap())
    .set_modified(std::time::SystemTime::now() - hour)
    .unwrap();
    assert_eq!(finds(&brain, "floorboard"), 0);
    let stay = delete_files(&places, std::slice::from_ref(&hash)).unwrap();
    assert_eq!(stay[&hash], [path]);
    assert_eq!(finds(&brain, "floorboard"), 1);
}

#[test]
fn a_source_whose_file_goes_before_its_page_names_it_is_stored_again() {
    let dir = tempfile::tempdir().unwrap();
    let places = places(dir.path());
    ahjo_brain_engine::make_repository(&places.pages).unwrap();
    let brain = Brain::open(&places).unwrap();
    let inbox = places.pages.join("inbox");
    let pages = || fs::read_dir(&inbox).unwrap().count();
    let words = ["sextant", "lantern", "compass", "harbour", "anchor"];
    for (at, word) in words.into_iter().enumerate() {
        let store = places.sources.join("sha256");
        // Takes the file away until there is a page that names it.
        let hash = std::thread::scope(|scope| {
            scope.spawn(|| {
                let began = std::time::Instant::now();
                while pages() == at && began.elapsed().as_secs() < 20 {
                    for shelf in fs::read_dir(&store).into_iter().flatten().flatten() {
                        for file in fs::read_dir(shelf.path()).into_iter().flatten().flatten() {
                            let _ = fs::remove_file(file.path());
                        }
                    }
                }
            });
            ingested(&brain, &long(word)).1
        });
        let shelf = store.join(&hash[..2]);
        assert!(shelf.join(format!("{hash}.md")).exists(), "{word}");
        assert_eq!(finds(&brain, word), 1, "{word}");
    }
}

#[test]
fn the_list_of_single_words_holds_none_of_it_either() {
    let dir = tempfile::tempdir().unwrap();
    let places = places(dir.path());
    let hash = stored(&places, "The tide comes in twice a day.\n");
    // As a server leaves it in a large brain.
    let db = rusqlite::Connection::open(places.index.join("words.sqlite")).unwrap();
    let ends: Vec<u8> = [16_u32.to_le_bytes(), 1_u32.to_le_bytes()].concat();
    db.execute(
        "INSERT OR REPLACE INTO word (is_archive, text, ends) VALUES (0, 'floorboard471142', ?)",
        [&ends],
    )
    .unwrap();
    empty_index(&places, &nothing(), &BTreeMap::new()).unwrap();
    let words: String = (db.query_row("SELECT text FROM word WHERE is_archive = 0", [], |row| {
        row.get(0)
    }))
    .unwrap();
    assert!(
        !words.contains("floorboard") && words.contains("tide"),
        "{words}"
    );
    drop((db, hash));
    let file = fs::read(places.index.join("words.sqlite")).unwrap();
    assert!(!file.windows(16).any(|some| some == b"floorboard471142"));
}

#[test]
fn what_could_not_be_compared_is_said_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    let places = places(dir.path());
    ahjo_brain_engine::make_repository(&places.pages).unwrap();
    let brain = Brain::open(&places).unwrap();
    brain.caught_up();
    let shelf = places.sources.join("sha256").join("00");
    fs::create_dir_all(&shelf).unwrap();
    let large = "words ".repeat(1024 * 1024);
    for (at, kind, bytes, why) in [
        (1, "pdf", "%PDF", Some(Why::NoText)),
        (2, "txt", "Two words", Some(Why::Short)),
        (3, "txt", large.as_str(), Some(Why::Large)),
        (4, "txt", "The tide comes in twice a day", None),
    ] {
        let hash = format!("{at:064x}");
        fs::write(shelf.join(format!("{hash}.{kind}")), bytes).unwrap();
        let found = find(&places, &hash).unwrap().original.uncompared;
        assert_eq!(
            found,
            why.map(|why| (hash, why)).into_iter().collect::<Vec<_>>()
        );
    }
    // A page whose text file is gone: the original was compared, that was not.
    let [there, gone] = [4, 5].map(|at| format!("{at:064x}"));
    let page = format!("---\nkind: source\nblob: {there}.txt\ntext: {gone}.md\n---\n# Odd\n");
    fs::write(places.pages.join("inbox/odd.md"), page).unwrap();
    brain.caught_up();
    let found = find(&places, "odd").unwrap().original.uncompared;
    assert_eq!(found, [(gone, Why::Missing)]);
}
