//! A desk outlives its machine: a backup made while it works holds
//! everything it had said was kept, and becomes the same desk elsewhere.

mod home;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use ahjo_desk_contract::{Ask, DeskBackedUp, SHOWN_PATH};
use home::{Home, http};

const ASK: &[&str] = &["ask", "--bead", "oil-1", "--title", "T"];

fn show(home: &Home, id: &str) -> Ask {
    serde_json::from_str(&home.desk(&["show", id, "--json"])).unwrap()
}

fn back_up(home: &Home, folder: &Path) -> DeskBackedUp {
    let out = home.desk(&["backup", folder.to_str().unwrap(), "--json"]);
    serde_json::from_str(&out).unwrap()
}

fn health(home: &Home) -> String {
    String::from_utf8(http(home, "GET /api/health", b"").body).unwrap()
}

#[test]
fn a_backup_made_while_asks_are_posted_and_answered_is_the_same_desk_elsewhere() {
    let home = Home::new("");
    let _server = home.serve();
    let place = tempfile::tempdir().unwrap();
    let folder = place.path().join("backup");
    home.file("oak.png", "oak");
    for _ in 0..3 {
        home.desk(&[ASK, &["--media", "oak.png"]].concat());
    }
    home.desk(&["answer", "Q1", "--comment", "Yes."]);
    let settled = ["Q1", "Q2", "Q3"].map(|id| show(&home, id));
    let is_over = AtomicBool::new(false);
    let before = std::thread::scope(|scope| {
        for _ in 0..2 {
            scope.spawn(|| {
                while !is_over.load(Ordering::Relaxed) {
                    let posted = home.desk(ASK);
                    let id = posted.split_whitespace().next().unwrap();
                    home.desk(&["answer", id, "--comment", "Go on."]);
                }
            });
        }
        let has_begun = || home.desk(&["list"]).lines().count() > 6;
        home.until("asks are being posted", has_begun);
        let mut before = Vec::new();
        for _ in 0..3 {
            let asks = home.desk(&["list", "--json"]);
            before = serde_json::from_str::<Vec<serde_json::Value>>(&asks).unwrap();
            assert_eq!(back_up(&home, &folder).lacks, []);
        }
        is_over.store(true, Ordering::Relaxed);
        before
    });

    let other = Home::new("");
    let said = other.desk(&["restore", folder.to_str().unwrap()]);
    assert!(!said.contains("settings were others"), "{said}");
    let _other = other.serve();
    for ask in settled {
        assert_eq!(show(&other, &ask.id), ask);
    }
    assert!(before.len() > 6);
    for line in &before {
        let there = show(&other, line["id"].as_str().unwrap());
        // It may have been answered between the list and the backup.
        let status = there.line().status.word();
        assert!(
            line["status"] == status || line["status"] == "open",
            "{line}"
        );
    }
    let picture = format!("GET {SHOWN_PATH}/desk/Q2/1/m1/oak.png");
    assert_eq!(http(&other, &picture, b"").body, b"oak");
    let answered = other.desk(&["answer", "Q2", "--comment", "Here too."]);
    assert!(answered.contains("Q2"), "{answered}");
}

#[test]
fn a_restore_writes_over_no_desk_and_a_backup_over_nothing_else() {
    let home = Home::new("");
    let server = home.serve();
    home.desk(ASK);
    let place = tempfile::tempdir().unwrap();
    let folder = place.path().join("backup");
    back_up(&home, &folder);
    let folder = folder.to_str().unwrap();

    let (_, said, code) = home.run(&["restore", folder]);
    assert!(code == 1 && said.contains("is in use"), "{said}");
    drop(server);
    let (_, said, code) = home.run(&["restore", folder]);
    assert!(
        code == 1 && said.contains("nothing is written over"),
        "{said}"
    );

    // A desk of its own with nothing on it yet is as good as none.
    let other = Home::new("");
    drop(other.serve());
    let file = other.config().join("main.toml");
    let text = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, format!("{text}# its own\n")).unwrap();
    other.desk(&["restore", folder]);
    let had = other.config().join("data/restored-settings.toml");
    assert_eq!(std::fs::read_to_string(had).unwrap(), text);
    let _server = other.serve();
    assert!(other.desk(&["list"]).contains("Q1"));
    let (_, said, code) = other.run(&["backup", folder]);
    assert!(
        code == 1 && said.contains("another desk's backup"),
        "{said}"
    );
    let files = other.file("photos/oak.png", "oak");
    let photos = files.parent().unwrap().to_str().unwrap();
    let (_, said, code) = other.run(&["backup", photos]);
    assert!(code == 1 && said.contains("holds something else"), "{said}");
    assert_eq!(std::fs::read_dir(photos).unwrap().count(), 1);
}

#[test]
fn the_next_backup_copies_only_new_files_and_one_cut_short_is_no_backup() {
    let home = Home::new("");
    let _server = home.serve();
    home.file("oak.png", "oak");
    home.file("ash.png", "ash");
    home.desk(&[ASK, &["--media", "oak.png"]].concat());
    let place = tempfile::tempdir().unwrap();
    let folder = place.path().join("backup");
    let first = back_up(&home, &folder);
    assert_eq!((first.files, first.copied), (1, 1));
    home.desk(&[ASK, &["--media", "ash.png", "oak.png"]].concat());
    let second = back_up(&home, &folder);
    assert_eq!((second.files, second.copied), (2, 1));
    let records = || {
        let names = std::fs::read_dir(&folder).unwrap();
        let names = names.map(|entry| entry.unwrap().file_name().into_string().unwrap());
        names
            .filter(|name| name.starts_with("records-"))
            .collect::<Vec<_>>()
    };
    assert_eq!(records().len(), 1);

    // The folder takes no more: the whole backup in it stays.
    home.file("elm.png", "elm");
    home.desk(&[ASK, &["--media", "elm.png"]].concat());
    let elm = &show(&home, "Q3").now.posted.media[0].files[0].hash;
    let blocked = folder.join("media").join(&elm[..2]);
    std::fs::write(&blocked, "in the way").unwrap();
    assert_eq!(home.run(&["backup", folder.to_str().unwrap()]).2, 1);
    std::fs::remove_file(&blocked).unwrap();

    // As it is until the first one ends.
    let whole = folder.join("backup.json");
    let text = std::fs::read(&whole).unwrap();
    std::fs::remove_file(&whole).unwrap();
    let other = Home::new("");
    let restore = ["restore", folder.to_str().unwrap()];
    let (_, said, code) = other.run(&restore);
    assert!(code == 1 && said.contains("never finished"), "{said}");
    std::fs::write(&whole, text).unwrap();

    let database = folder.join(&records()[0]);
    let sound = std::fs::read(&database).unwrap();
    std::fs::write(&database, &sound[..sound.len() / 2]).unwrap();
    let (_, said, code) = other.run(&restore);
    assert!(
        code == 1 && said.contains("not what was backed up"),
        "{said}"
    );
    assert!(!other.config().join("data/desk.sqlite").exists());
    std::fs::write(&database, sound).unwrap();
    other.desk(&restore);
    let _other = other.serve();
    assert_eq!(other.desk(&["list"]).lines().count(), 2);
}

#[test]
fn a_file_that_is_away_is_named_and_so_are_backups_that_do_not_come() {
    let home = Home::new(
        "[desk]\nmedia = \"../../../big\"\n[desk.backup]\nfolder = \"../../../backup\"\n",
    );
    let big = home.dir.path().join("big");
    std::fs::create_dir(&big).unwrap();
    let _server = home.serve();
    assert!(
        health(&home).contains("There is no backup"),
        "{}",
        health(&home)
    );
    home.file("oak.png", "oak");
    home.desk(&[ASK, &["--media", "oak.png"]].concat());
    home.until("the copy is moved", || {
        let mut near = std::fs::read_dir(home.config().join("data/media")).unwrap();
        near.all(|folder| {
            let folder = folder.unwrap().path();
            folder.is_file() || std::fs::read_dir(folder).unwrap().count() == 0
        })
    });

    let away = home.dir.path().join("away");
    std::fs::rename(&big, &away).unwrap();
    let (out, said, code) = home.run(&["backup"]);
    assert_eq!(code, 1, "{out}");
    assert!(
        said.contains("Q1 oak.png") && said.contains("is not there"),
        "{said}"
    );
    assert!(health(&home).contains("lacks 1 files"), "{}", health(&home));
    std::fs::rename(&away, &big).unwrap();
    home.desk(&["backup"]);
    assert!(health(&home).contains("\"needs\":[]"), "{}", health(&home));

    let backup = home.dir.path().join("backup");
    std::fs::rename(&backup, &away).unwrap();
    home.file("backup", "in the way");
    assert_eq!(home.run(&["backup"]).2, 1);
    assert!(
        health(&home).contains("The last backup to"),
        "{}",
        health(&home)
    );
}
