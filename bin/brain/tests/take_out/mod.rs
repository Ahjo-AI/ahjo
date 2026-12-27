//! `brain take-out`, at a terminal of its own. The backup's program is a fake
//! that writes down what it was asked.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::{Home, holds, in_git};

const BLOB: &str = "Dear Ada, the brass sextant lies under the third floorboard of the boathouse, \
                    and nobody but you is to know of it.\n";
const TEXT: &str = "The letter says in short that a sextant is hidden in the boathouse.\n";
const OTHER: &str = "The tide table for the harbour, which has nothing to do with any letter.\n";
/// The hashes of the three.
const BLOB_HASH: &str = "926498c0760988c9606b6fdbe2d582304a26a0c9be597cd51e32ba652f82a0fb";
const TEXT_HASH: &str = "17d63791096f89ffb09835a169cf6bdb4ba1cf609d2a40bb277c7ca5f408d347";
const OTHER_HASH: &str = "c58f269d64859b67d937bcc961f77fc430e397af0ecfb19e1185faad23374cf0";
/// Refuses a file that is in the store only when it begins, as the real one.
const PROGRAM: &str = r#"#!/bin/sh
echo "$@" >> "$0.asked"
store="$2"
shift 2
for hash; do
  for file in "$store"/sha256/*/"$hash".*; do
    [ -e "$0.begun" ] || [ ! -e "$file" ] || { echo "$hash is still in the store" >&2; exit 1; }
  done
done
[ ! -e "$0.fails" ] || { : > "$0.begun"; echo no net >&2; echo "Nothing was changed." >&2; exit 3; }
rm -f "$0.begun"
[ ! -e "$0.brings" ] || cp "$0.brings" "$(cat "$0.to")"
[ ! -e "$0.dry" ] || { echo 'Dry run. Nothing was changed.'; exit 0; }
echo 'The backup no longer holds it.'
for hash; do
  grep -qs "$hash" "$0.forgets" || echo "gone $hash"
done
"#;
const POINTS: &[&str] = &[
    "noted", "page", "aside", "removed", "files", "index", "backup",
];

struct Made {
    home: Home,
    _serving: super::Serving,
}

fn source(title: &str, fields: &str) -> String {
    format!("---\nkind: source\nsummary: \"{title}\"\nstored: blob\n{fields}---\n# {title}\n")
}

impl Made {
    fn new(more: &[(&str, &str)]) -> Made {
        let [blob, text, other] = [BLOB_HASH, TEXT_HASH, OTHER_HASH];
        let letter = source(
            "Letter",
            &format!(
                "sha256: {blob}\nblob: /old/place/sha256/{}/{blob}.txt\ntext: {text}.md\n\
                 origin_path: /home/robin/letter.txt\n",
                &blob[..2]
            ),
        );
        let tide = source("Tide", &format!("sha256: {other}\nblob: {other}.txt\n"));
        let quote = "---\nkind: note\nsummary: \"A quote\"\n---\n# Quote\n\nAda: **the brass \
                     sextant** lies under the third\nfloorboard of the boathouse.\n";
        let mut pages = vec![
            ("evidence/letter.md", letter.as_str()),
            ("evidence/tide.md", &tide),
            ("knowledge/boats/quote.md", quote),
            ("knowledge/boats/plain.md", super::NOTE),
        ];
        pages.extend(more);
        let home = in_git(&pages);
        let program = home.dir.path().join("empty-backup");
        std::fs::write(&program, PROGRAM).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut set = std::fs::read_to_string(home.file()).unwrap();
        set.push_str(&format!(
            "sources = '{}'\n[brain.backup]\ntake_out = '{}'\n",
            home.dir.path().join("sources").display(),
            program.display()
        ));
        std::fs::write(home.file(), set).unwrap();
        for (hash, kind, bytes) in [
            (blob, "txt", BLOB),
            (text, "md", TEXT),
            (other, "txt", OTHER),
        ] {
            let shelf = home.dir.path().join("sources/sha256").join(&hash[..2]);
            std::fs::create_dir_all(&shelf).unwrap();
            std::fs::write(shelf.join(format!("{hash}.{kind}")), bytes).unwrap();
        }
        let serving = home.serve();
        Made {
            home,
            _serving: serving,
        }
    }

    /// What the user sees and the exit code, none for a run that was killed.
    /// `typed` is typed once it is asked for.
    fn run(&self, name: &str, typed: &str, ends_at: Option<&str>) -> (String, Option<i32>) {
        self.run_while(name, typed, ends_at, || {})
    }

    /// As `run`, with something that happens while the user is asked.
    fn run_while(
        &self,
        name: &str,
        typed: &str,
        ends_at: Option<&str>,
        meanwhile: impl FnOnce(),
    ) -> (String, Option<i32>) {
        use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
        let user = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
        grantpt(&user).unwrap();
        unlockpt(&user).unwrap();
        let path = ptsname(&user, Vec::new()).unwrap();
        let terminal = (std::fs::File::options().read(true).write(true))
            .open(path.to_str().unwrap())
            .unwrap();
        let mut user = std::fs::File::from(user);
        let mut command = self.home.command(&["take-out", name]);
        if let Some(point) = ends_at {
            command.env("BRAIN_TAKING_OUT_ENDS_AT", point);
        }
        let mut child = command
            .stdin(terminal.try_clone().unwrap())
            .stdout(terminal.try_clone().unwrap())
            .stderr(terminal)
            .spawn()
            .unwrap();
        // The command holds the terminal open in this process until dropped.
        drop(command);
        let (mut said, mut part) = (Vec::new(), [0; 4096]);
        let mut meanwhile = Some(meanwhile);
        // The end of a terminal that nobody has open any more is an error.
        while let Ok(count @ 1..) = user.read(&mut part) {
            said.extend(&part[..count]);
            if String::from_utf8_lossy(&said).contains("To take it out, type")
                && let Some(meanwhile) = meanwhile.take()
            {
                meanwhile();
                writeln!(user, "{typed}").unwrap();
            }
        }
        let said = String::from_utf8(said).unwrap().replace("\r\n", "\n");
        (said, child.wait().unwrap().code())
    }

    /// The stored files and the pages, without what Git keeps.
    fn files(&self) -> BTreeMap<String, Vec<u8>> {
        let mut found = BTreeMap::new();
        for folder in ["sources", "pages"] {
            read_all(self.home.dir.path(), folder, &mut found);
        }
        found
    }

    /// Moves the index to `away`. The server would make another at once in a
    /// folder where it can, so one where it cannot takes its place.
    fn move_the_index_away(&self) {
        let data = self.home.config().join("data");
        let [index, none] = ["index", "none"].map(|name| data.join(name));
        std::fs::create_dir(&none).unwrap();
        std::fs::set_permissions(&none, std::fs::Permissions::from_mode(0o555)).unwrap();
        std::fs::rename(&index, data.join("away")).unwrap();
        while std::fs::rename(&none, &index).is_err() {
            let _ = std::fs::remove_dir_all(&index);
        }
    }

    /// Puts the letter in the store once more, with a page that names it.
    fn put_in_again(&self) {
        std::fs::write(self.stored(BLOB_HASH, "txt"), BLOB).unwrap();
        let again = source(
            "Again",
            &format!("sha256: {BLOB_HASH}\nblob: {BLOB_HASH}.txt\n"),
        );
        self.home.write("evidence/again.md", &again);
        self.commit();
    }

    /// What was done by hand, as whoever files the pages leaves it.
    fn commit(&self) {
        self.home.git(&["add", "-A"]);
        self.home.git(&["commit", "-q", "-m", "x"]);
    }

    fn stored(&self, hash: &str, kind: &str) -> std::path::PathBuf {
        let shelf = self.home.dir.path().join("sources/sha256").join(&hash[..2]);
        shelf.join(format!("{hash}.{kind}"))
    }

    fn beside(&self, end: &str) -> std::path::PathBuf {
        self.home.dir.path().join(format!("empty-backup.{end}"))
    }

    fn page(&self, path: &str) -> std::path::PathBuf {
        self.home.dir.path().join("pages").join(path)
    }

    /// Those that are left of `before` once the letter is taken out.
    fn without_letter(&self, mut before: BTreeMap<String, Vec<u8>>) -> BTreeMap<String, Vec<u8>> {
        let is_its = |path: &String| {
            path.contains(BLOB_HASH) || path.contains(TEXT_HASH) || path.ends_with("letter.md")
        };
        let all = before.len();
        before.retain(|path, _| !is_its(path));
        assert_eq!(before.len(), all - 3);
        before
    }

    fn asked(&self) -> String {
        std::fs::read_to_string(self.home.dir.path().join("empty-backup.asked")).unwrap_or_default()
    }

    /// The status has more to say here, as these homes have no model.
    fn assert_nothing_waits(&self) {
        let status = self.home.json(&["status"]);
        assert!(status["taking_out_fault"].is_null(), "{status}");
    }

    fn assert_not_found(&self) {
        let found = self.home.json(&["search", "floorboard"]);
        assert!(!found.to_string().contains("letter.md"), "{found}");
        let mut index = BTreeMap::new();
        read_all(&self.home.config(), "data/index", &mut index);
        assert!(!index.is_empty());
        for (path, bytes) in index {
            for words in [BLOB.trim_end(), TEXT.trim_end()] {
                let has = (bytes.windows(words.len())).any(|some| some == words.as_bytes());
                assert!(!has, "{path} still has it");
            }
        }
    }
}

fn read_all(root: &Path, folder: &str, found: &mut BTreeMap<String, Vec<u8>>) {
    for entry in std::fs::read_dir(root.join(folder)).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        let path = format!("{folder}/{name}");
        if entry.file_type().unwrap().is_dir() {
            if name != ".git" {
                read_all(root, &path, found);
            }
        } else {
            found.insert(path, std::fs::read(entry.path()).unwrap());
        }
    }
}

#[test]
fn an_original_goes_from_everywhere_and_nothing_else_does() {
    let made = Made::new(&[]);
    let before = made.files();
    let found = made.home.json(&["search", "floorboard"]);
    assert!(found.to_string().contains("letter.md"), "{found}");

    let (said, code) = made.run("Letter", "letter", None);
    assert_eq!(code, Some(0), "{said}");
    let sources = made.home.dir.path().join("sources");
    let asked = format!(
        "--sources {} {} {}\n",
        sources.display(),
        BLOB_HASH,
        TEXT_HASH
    );
    assert_eq!(made.asked(), asked);
    let (told, done) = said.split_once("To take it out, type letter: ").unwrap();
    holds(
        told,
        &[
            "with no way back",
            "  the page evidence/letter.md",
            &format!("  the file {}….txt, {} bytes", &BLOB_HASH[..12], BLOB.len()),
            &format!("  the file {}….md", &TEXT_HASH[..12]),
            "  these files in the backup, also in its older versions",
            "These pages may quote it or name it by its fingerprint, a long number made from the \
             file, and are not changed:\n  knowledge/boats/quote.md\n",
        ],
    );
    holds(
        done,
        &[
            "Its page is deleted.",
            "None of its files is in the folder of originals any more.",
            "The search index holds nothing of it.",
            "The backup's program says: The backup no longer holds it.",
            "Taken out: letter.",
            "What remains elsewhere:",
            "Older versions of its page can still be read, here.",
            "/home/robin/letter.txt",
            "  knowledge/boats/quote.md",
        ],
    );
    assert!(
        !said.contains("plain.md") && !said.contains("tide.md"),
        "{said}"
    );
    // What the program says to this command alone is not shown.
    assert!(!said.contains("gone 9"), "{said}");
    // Words for a person who has never seen Git.
    for word in ["Git", "hash", "history", "commit", "push", "unlinked"] {
        assert!(!said.contains(word), "{word}: {said}");
    }
    assert_eq!(made.files(), made.without_letter(before));
    made.assert_not_found();
    made.assert_nothing_waits();
}

#[test]
fn one_that_is_killed_at_any_step_is_named_and_finished() {
    std::thread::scope(|scope| {
        for point in POINTS {
            scope.spawn(move || {
                let made = Made::new(&[]);
                let before = made.files();
                let (said, code) = made.run("letter", "letter", Some(point));
                assert_eq!(code, None, "{point}: {said}");
                holds(
                    &made.home.brain(&["status"]),
                    &[
                        "Taking out letter is not finished",
                        "run brain take-out letter",
                    ],
                );
                let (said, code) = made.run("quote", "quote", None);
                assert_eq!(code, Some(1), "{point}: {said}");
                holds(&said, &["run brain take-out letter first"]);
                // By any of its names, and it does not ask again.
                let (said, code) = made.run(BLOB_HASH, "", None);
                assert_eq!(code, Some(0), "{point}: {said}");
                holds(&said, &["Going on with letter", "Taken out: letter."]);
                assert!(!said.contains("type letter"), "{point}: {said}");
                assert!(made.asked().contains(BLOB_HASH), "{point}");
                assert_eq!(made.files(), made.without_letter(before), "{point}");
                made.assert_not_found();
                made.assert_nothing_waits();
            });
        }
    });
}

#[test]
fn a_backup_that_could_not_be_emptied_is_told_until_it_is() {
    let made = Made::new(&[]);
    let fails = made.home.dir.path().join("empty-backup.fails");
    std::fs::write(&fails, "").unwrap();
    let (said, code) = made.run("letter", "letter", None);
    assert_eq!(code, Some(1), "{said}");
    holds(
        &said,
        &[
            "It is gone from the brain, and the backup may still hold it. This is not finished.\n",
            "  no net\nRun brain take-out letter again",
        ],
    );
    // What is done comes first, and nothing says that nothing is.
    let at = |words: &str| said.find(words).unwrap();
    assert!(at("gone from the brain") < at("no net"), "{said}");
    assert!(!said.contains("Nothing was changed"), "{said}");
    assert!(!said.contains("Taken out"), "{said}");
    let status = made.home.json(&["status"]);
    holds(
        status["taking_out_fault"].as_str().unwrap(),
        &["gone from the brain, and the backup may still hold it"],
    );
    std::fs::remove_file(fails).unwrap();
    assert_eq!(made.run("letter", "", None).1, Some(0));
    made.assert_nothing_waits();
}

#[test]
fn nothing_goes_without_a_person_who_types_its_name() {
    let made = Made::new(&[]);
    let before = made.files();
    let is_whole = |said: &str| {
        assert_eq!(made.files(), before, "{said}");
        assert_eq!(made.asked(), "", "{said}");
        made.assert_nothing_waits();
    };
    let (_, err, code) = made.home.run(&["take-out", "letter"]);
    assert_eq!(code, 2, "{err}");
    holds(&err, &["run it yourself in a terminal"]);
    is_whole(&err);
    for typed in ["", "yes", "Letter", "tide"] {
        let (said, code) = made.run("letter", typed, None);
        assert_eq!(code, Some(1), "{said}");
        holds(&said, &["Nothing was changed."]);
        is_whole(&said);
    }
    // One with no original, and one that is not there.
    for name in ["plain", "no-such-page"] {
        let (said, code) = made.run(name, name, None);
        assert_eq!(code, Some(1), "{said}");
        is_whole(&said);
    }
    // No request to the server starts it, so no chat, agent or app can.
    assert!((ahjo_brain_contract::pages::NAMES.iter()).all(|name| !name.contains("take")));
}

#[test]
fn a_page_that_others_link_to_is_not_taken_out() {
    let linking = "---\nkind: note\nsummary: \"L\"\n---\n# L\n\nSee [[letter]].\n";
    let related = "---\nkind: note\nsummary: \"R\"\nderived_from: [\"[[letter]]\"]\n---\n# R\n";
    let made = Made::new(&[
        ("knowledge/boats/linking.md", linking),
        ("knowledge/boats/related.md", related),
    ]);
    let before = made.files();
    let (said, code) = made.run("letter", "letter", None);
    assert_eq!(code, Some(1), "{said}");
    holds(
        &said,
        &[
            "Nothing was changed.",
            "  knowledge/boats/linking.md\n  knowledge/boats/related.md",
        ],
    );
    assert_eq!(made.files(), before);
    assert_eq!(made.asked(), "");
}

#[test]
fn a_file_stays_while_another_page_names_it() {
    let blob = BLOB_HASH;
    let twin = source("Twin", &format!("sha256: {blob}\nblob: {blob}.txt\n"));
    let made = Made::new(&[("expired/boats/twin.md", &twin)]);
    let mut before = made.files();
    let (said, code) = made.run("letter", "letter", None);
    assert_eq!(code, Some(0), "{said}");
    holds(
        &said,
        &[
            "stays, as these pages name it too:\n  expired/boats/twin.md",
            "but for the files",
        ],
    );
    before.retain(|path, _| !path.ends_with("letter.md") && !path.contains(TEXT_HASH));
    assert_eq!(made.files(), before);
    assert!(!made.asked().contains(BLOB_HASH));
    assert!(made.asked().contains(TEXT_HASH));

    // By its hash, now that one page names it.
    let (said, code) = made.run(BLOB_HASH, "twin", None);
    assert_eq!(code, Some(0), "{said}");
    before.retain(|path, _| !path.ends_with("twin.md") && !path.contains(BLOB_HASH));
    assert_eq!(made.files(), before);
    assert!(made.asked().contains(BLOB_HASH));

    // No page is left that names it, and it is not in the store: the backup
    // may hold it all the same.
    let asked = made.asked();
    let (said, code) = made.run(BLOB_HASH, &BLOB_HASH[..12], None);
    assert_eq!(code, Some(0), "{said}");
    holds(
        &said,
        &["which is not here any more", "The backup's program says"],
    );
    assert_eq!(made.files(), before);
    let more = made.asked().strip_prefix(&asked).unwrap().to_owned();
    assert!(more.ends_with(&format!(" {BLOB_HASH}\n")) && more.lines().count() == 1);
    // Without a program there is nowhere to look.
    let set = std::fs::read_to_string(made.home.file()).unwrap();
    let end = set.find("[brain.backup]").unwrap();
    std::fs::write(made.home.file(), &set[..end]).unwrap();
    let (said, code) = made.run(BLOB_HASH, &BLOB_HASH[..12], None);
    assert_eq!(code, Some(1), "{said}");
    holds(
        &said,
        &["is not in the folder of originals", "Nothing was changed"],
    );
    assert!(before.keys().any(|path| path.contains(OTHER_HASH)));
}

#[test]
fn a_file_that_a_page_names_meanwhile_is_put_back() {
    let made = Made::new(&[]);
    let mut before = made.files();
    let (said, code) = made.run("letter", "letter", Some("aside"));
    assert_eq!(code, None, "{said}");
    let again = source("Again", &format!("blob: {}.txt\n", BLOB_HASH));
    made.home.write("evidence/again.md", &again);
    let (said, code) = made.run("letter", "", None);
    assert_eq!(code, Some(0), "{said}");
    holds(
        &said,
        &["stays, as these pages name it:\n  evidence/again.md"],
    );
    before.retain(|path, _| !path.ends_with("letter.md") && !path.contains(TEXT_HASH));
    before.insert("pages/evidence/again.md".into(), again.into_bytes());
    assert_eq!(made.files(), before);
    assert!(!made.asked().contains(BLOB_HASH));
}

#[test]
fn a_page_that_changed_after_a_run_was_cut_off_is_asked_about_again() {
    let made = Made::new(&[]);
    let (_, code) = made.run("letter", "letter", Some("noted"));
    assert_eq!(code, None);
    made.home.brain(&[
        "edit",
        "letter",
        "-m",
        "x",
        "--old",
        "# Letter",
        "--new",
        "# The letter",
    ]);
    let before = made.files();
    let (said, code) = made.run("letter", "no", None);
    assert_eq!(code, Some(1), "{said}");
    holds(
        &said,
        &[
            "Its page has changed",
            "type letter",
            "Nothing was changed.",
        ],
    );
    assert_eq!(made.files(), before);
    assert_eq!(made.run("letter", "letter", None).1, Some(0));
    assert_eq!(made.files(), made.without_letter(before));
}

#[test]
fn a_page_that_was_moved_after_a_cut_is_asked_about_where_it_is_now() {
    for (to, name) in [
        ("knowledge/boats/letter.md", "letter"),
        ("evidence/old-letter.md", "old-letter"),
    ] {
        let made = Made::new(&[]);
        let all = made.files();
        assert_eq!(made.run("letter", "letter", Some("noted")).1, None);
        std::fs::rename(made.page("evidence/letter.md"), made.page(to)).unwrap();
        made.commit();
        let before = made.files();
        let (said, code) = made.run("letter", "no", None);
        assert_eq!(code, Some(1), "{said}");
        let at = format!("Its page is now at {to}");
        holds(
            &said,
            &[&at, &format!("type {name}:"), "Nothing was changed."],
        );
        assert_eq!(made.files(), before);
        made.assert_nothing_waits();
        let (said, code) = made.run(name, name, None);
        assert_eq!(code, Some(0), "{said}");
        assert_eq!(made.files(), made.without_letter(all));
        made.assert_not_found();
    }
}

#[test]
fn a_page_that_moves_while_the_user_is_asked_is_not_said_to_be_deleted() {
    let made = Made::new(&[]);
    let all = made.files();
    let (said, code) = made.run_while("letter", "letter", None, || {
        let to = made.page("knowledge/boats/letter.md");
        std::fs::rename(made.page("evidence/letter.md"), to).unwrap();
        made.commit();
    });
    assert_eq!(code, Some(1), "{said}");
    holds(&said, &["now at knowledge/boats/letter.md", "not finished"]);
    assert!(!said.contains("is deleted"), "{said}");
    assert_eq!(made.files().len(), all.len());
    let (said, code) = made.run("letter", "letter", None);
    assert_eq!(code, Some(0), "{said}");
    assert_eq!(made.files(), made.without_letter(all));
}

#[test]
fn a_page_made_anew_after_the_first_was_deleted_does_not_end_the_work() {
    let made = Made::new(&[]);
    let mut before = made.files();
    assert_eq!(made.run("letter", "letter", Some("page")).1, None);
    // It names the original alone, not the text that was made from it.
    let new = source(
        "Letter",
        &format!("sha256: {BLOB_HASH}\nblob: {BLOB_HASH}.txt\n"),
    );
    made.home.write("knowledge/boats/letter.md", &new);
    let (said, code) = made.run("letter", "no", None);
    assert_eq!(code, Some(1), "{said}");
    holds(
        &made.home.brain(&["status"]),
        &["Taking out letter is not finished"],
    );
    // The server refuses to delete it, which does not end the work either.
    let (said, code) = made.run("letter", "letter", None);
    assert_eq!(code, Some(1), "{said}");
    holds(&said, &["not committed", "not finished"]);
    assert!(made.stored(TEXT_HASH, "md").exists());
    made.commit();
    let (said, code) = made.run("letter", "letter", None);
    assert_eq!(code, Some(0), "{said}");
    before = made.without_letter(before);
    assert_eq!(made.files(), before);
}

#[test]
fn nothing_is_changed_when_the_store_lacks_the_original() {
    let made = Made::new(&[]);
    let before = made.files();
    let sources = made.home.dir.path().join("sources");
    let set = std::fs::read_to_string(made.home.file()).unwrap();
    let parent = made.home.dir.path().display().to_string();
    let wrong = set.replace(&format!("'{}'", sources.display()), &format!("'{parent}'"));
    assert_ne!(set, wrong);
    std::fs::write(made.home.file(), &wrong).unwrap();
    let (said, code) = made.run("letter", "letter", None);
    assert_eq!(code, Some(1), "{said}");
    holds(
        &said,
        &["is not in the folder of originals", "Nothing was changed"],
    );
    assert_eq!(
        (made.files(), made.asked()),
        (before.clone(), String::new())
    );
    made.assert_nothing_waits();

    // Nor when the setting is changed after a cut.
    for point in ["noted", "files"] {
        std::fs::write(made.home.file(), &set).unwrap();
        assert_eq!(made.run("letter", "letter", Some(point)).1, None);
        let cut = made.files();
        std::fs::write(made.home.file(), &wrong).unwrap();
        let (said, code) = made.run("letter", "letter", None);
        assert_eq!(code, Some(1), "{point}: {said}");
        holds(
            &said,
            &["was begun with the folder of originals", "not finished"],
        );
        assert_eq!((made.files(), made.asked()), (cut, String::new()));
    }
    std::fs::write(made.home.file(), &set).unwrap();
    assert_eq!(made.run("letter", "", None).1, Some(0));
    assert_eq!(made.files(), made.without_letter(before));
}

#[test]
fn a_file_put_in_again_stays_and_the_old_copy_leaves_the_backup() {
    let made = Made::new(&[]);
    std::fs::write(made.beside("fails"), "").unwrap();
    assert_eq!(made.run("letter", "letter", None).1, Some(1));
    std::fs::remove_file(made.beside("fails")).unwrap();
    made.put_in_again();
    let before = made.files();
    let (said, code) = made.run("letter", "", None);
    assert_eq!(code, Some(0), "{said}");
    holds(
        &said,
        &[
            "has been put in again",
            "  evidence/again.md",
            "The backup no longer holds it.",
            "but for the files that stay",
        ],
    );
    assert!(!said.contains("was not touched"), "{said}");
    assert_eq!(made.asked().matches(BLOB_HASH).count(), 2);
    assert_eq!(made.files(), before);
    made.assert_nothing_waits();
}

#[test]
fn a_file_put_in_again_before_the_backup_was_begun_does_not_end_the_work() {
    let made = Made::new(&[]);
    let all = made.files();
    assert_eq!(made.run("letter", "letter", Some("index")).1, None);
    made.put_in_again();
    let (said, code) = made.run("letter", "", None);
    assert_eq!(code, Some(1), "{said}");
    holds(
        &said,
        &[
            "is still in the store",
            "brain delete",
            "can be added once more",
            "  evidence/again.md",
            "not finished",
        ],
    );
    assert!(!said.contains("Taken out"), "{said}");
    let page = made.home.json(&["show", "again"]);
    let base = page["version"].as_str().unwrap();
    (made.home).brain(&["delete", "again", "-m", "x", "--base", base]);
    let (said, code) = made.run("letter", "", None);
    assert_eq!(code, Some(0), "{said}");
    assert_eq!(made.files(), made.without_letter(all));
}

#[test]
fn an_unreadable_page_met_on_the_way_says_what_was_done() {
    let made = Made::new(&[]);
    let odd = made.page("knowledge/boats/plain.md");
    let rights = |mode| std::fs::set_permissions(&odd, std::fs::Permissions::from_mode(mode));
    assert_eq!(made.run("letter", "letter", Some("page")).1, None);
    rights(0o000).unwrap();
    let (said, code) = made.run("letter", "", None);
    assert_eq!(code, Some(1), "{said}");
    holds(&said, &["plain.md cannot be read", "not finished"]);
    assert!(!said.contains("nothing was"), "{said}");
    rights(0o644).unwrap();
    // Met in the first run, it stops all of it.
    assert_eq!(made.run("letter", "", None).1, Some(0));
    rights(0o000).unwrap();
    let (said, code) = made.run("tide", "tide", None);
    assert_eq!(code, Some(1), "{said}");
    holds(&said, &["plain.md cannot be read", "Nothing was changed."]);
    rights(0o644).unwrap();

    // Met between the page and the files.
    let made = Made::new(&[]);
    let odd = made.page("notes.md");
    std::fs::write(&odd, "x").unwrap();
    let (said, code) = made.run_while("letter", "letter", None, || {
        std::fs::set_permissions(&odd, std::fs::Permissions::from_mode(0o000)).unwrap();
    });
    assert_eq!(code, Some(1), "{said}");
    holds(
        &said,
        &[
            "Its page is deleted, and its files may still be here",
            "not finished",
        ],
    );
    assert!(!said.to_lowercase().contains("nothing was"), "{said}");
    assert!(made.stored(BLOB_HASH, "txt").exists());
}

#[test]
fn it_is_taken_out_only_once_nothing_holds_it_at_the_end() {
    let made = Made::new(&[]);
    // Something puts the file back at the last moment.
    std::fs::write(made.beside("brings"), BLOB).unwrap();
    let to = made.stored(BLOB_HASH, "txt");
    std::fs::write(made.beside("to"), to.to_str().unwrap()).unwrap();
    let (said, code) = made.run("letter", "letter", None);
    assert_eq!(code, Some(1), "{said}");
    holds(&said, &["this still holds it:", BLOB_HASH, "not finished"]);
    assert!(!said.contains("Taken out"), "{said}");
    std::fs::remove_file(made.beside("brings")).unwrap();
    assert_eq!(made.run("letter", "", None).1, Some(0));
    assert!(!to.exists());
}

#[test]
fn a_backup_that_no_program_is_named_for_is_among_what_remains() {
    let made = Made::new(&[]);
    let set = std::fs::read_to_string(made.home.file()).unwrap();
    let end = set.find("[brain.backup]").unwrap();
    std::fs::write(made.home.file(), &set[..end]).unwrap();
    // A folder that is not there, so nothing leaves this machine.
    let remote = made.home.dir.path().join("github.com/robin.git");
    (made.home).git(&["remote", "add", "origin", remote.to_str().unwrap()]);
    let (said, code) = made.run("letter", "letter", None);
    assert_eq!(code, Some(0), "{said}");
    holds(&said, &["can still be read, here and on GitHub."]);
    let (_, remains) = said.split_once("What remains elsewhere:").unwrap();
    holds(remains, &["Any backup of the brain's originals"]);
}

#[test]
fn a_backup_that_is_owed_stays_so_when_its_setting_goes() {
    for point in [None, Some("noted"), Some("index")] {
        let made = Made::new(&[]);
        let set = std::fs::read_to_string(made.home.file()).unwrap();
        let fails = made.beside("fails");
        std::fs::write(&fails, "").unwrap();
        assert_ne!(made.run("letter", "letter", point).1, Some(0));
        let end = set.find("[brain.backup]").unwrap();
        std::fs::write(made.home.file(), &set[..end]).unwrap();
        for _ in 0..2 {
            let (said, code) = made.run("letter", "", None);
            assert_eq!(code, Some(1), "{point:?}: {said}");
            holds(
                &said,
                &[
                    "take_out under [brain.backup] in ",
                    made.home.file().to_str().unwrap(),
                    "/empty-backup",
                    "not finished",
                ],
            );
            assert!(!said.contains("Taken out"), "{said}");
        }
        std::fs::write(made.home.file(), &set).unwrap();
        std::fs::remove_file(fails).unwrap();
        assert_eq!(made.run("letter", "", None).1, Some(0));
        made.assert_nothing_waits();
    }
}

#[test]
fn an_original_that_only_the_backup_holds_goes_in_one_run() {
    let made = Made::new(&[]);
    std::fs::remove_file(made.stored(BLOB_HASH, "txt")).unwrap();
    let (said, code) = made.run("letter", "letter", None);
    assert_eq!(code, Some(0), "{said}");
    holds(&said, &["which is not here any more", "Taken out: letter."]);
    assert!(made.asked().contains(BLOB_HASH) && made.asked().contains(TEXT_HASH));
    assert!(!made.page("evidence/letter.md").exists());
    assert!(!made.stored(TEXT_HASH, "md").exists());
    assert!(made.stored(OTHER_HASH, "txt").exists());
    made.assert_nothing_waits();

    // A folder with nothing that the pages name may be the wrong one.
    let made = Made::new(&[]);
    for (hash, kind) in [(BLOB_HASH, "txt"), (TEXT_HASH, "md"), (OTHER_HASH, "txt")] {
        std::fs::remove_file(made.stored(hash, kind)).unwrap();
    }
    let (said, code) = made.run("letter", "letter", None);
    assert_eq!(code, Some(1), "{said}");
    holds(
        &said,
        &["may name the wrong folder", "Nothing was changed."],
    );
    assert!(made.page("evidence/letter.md").exists() && made.asked().is_empty());
}

#[test]
fn a_program_that_does_not_say_of_each_file_that_it_is_gone_has_not_ended_the_work() {
    for (end, hash) in [("dry", BLOB_HASH), ("forgets", TEXT_HASH)] {
        let made = Made::new(&[]);
        std::fs::write(made.beside(end), hash).unwrap();
        let (said, code) = made.run("letter", "letter", None);
        assert_eq!(code, Some(1), "{said}");
        let why = format!("did not say that {hash} is gone");
        holds(&said, &["gone from the brain", &why, "not finished"]);
        assert!(!said.contains("Taken out"), "{said}");
        std::fs::remove_file(made.beside(end)).unwrap();
        assert_eq!(made.run("letter", "", None).1, Some(0));
    }
}

#[test]
fn an_index_that_was_moved_before_the_first_run_is_told_with_what_to_do() {
    let made = Made::new(&[]);
    let before = made.files();
    made.move_the_index_away();
    let (said, code) = made.run("letter", "letter", None);
    assert_eq!(code, Some(1), "{said}");
    holds(&said, &["Start Ahjo Brain again", "Nothing was changed."]);
    assert_eq!((made.files(), made.asked()), (before, String::new()));
}

#[test]
fn an_index_that_is_not_where_it_should_be_leaves_the_work_unfinished() {
    let made = Made::new(&[]);
    let all = made.files();
    let data = made.home.config().join("data");
    let [index, away] = ["index", "away"].map(|name| data.join(name));
    assert_eq!(made.run("letter", "letter", Some("page")).1, None);
    made.move_the_index_away();
    let file = index.join("words.sqlite");
    for _ in 0..2 {
        let (said, code) = made.run("letter", "", None);
        assert_eq!(code, Some(1), "{said}");
        holds(
            &said,
            &[file.to_str().unwrap(), "not there", "not finished"],
        );
        assert!(!said.contains("Taken out"), "{said}");
    }
    std::fs::remove_dir(&index).unwrap();
    std::fs::rename(&away, &index).unwrap();
    let (said, code) = made.run("letter", "", None);
    assert_eq!(code, Some(0), "{said}");
    assert_eq!(made.files(), made.without_letter(all));
    made.assert_not_found();
}

#[test]
fn an_index_that_the_server_made_anew_is_not_taken_for_the_one_that_was_moved() {
    let made = Made::new(&[]);
    let data = made.home.config().join("data");
    let file = data.join("index/words.sqlite");
    assert_eq!(made.run("letter", "letter", Some("page")).1, None);
    std::fs::rename(data.join("index"), data.join("away")).unwrap();
    // A page that is written has the server look at its index.
    let began = std::time::Instant::now();
    for at in 0.. {
        made.home
            .write(&format!("knowledge/boats/more-{at}.md"), super::NOTE);
        let (found, _, code) = made.home.run(&["search", "tide"]);
        if file.exists() && code == 0 && found.contains("tide") {
            break;
        }
        assert!(began.elapsed().as_secs() < 30, "{found}");
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let (said, code) = made.run("letter", "", None);
    assert_eq!(code, Some(1), "{said}");
    holds(
        &said,
        &["was made anew", "delete it yourself", "not finished"],
    );
    assert!(!said.contains("Taken out"), "{said}");
    let (said, code) = made.run("letter", "", None);
    assert_eq!(code, Some(0), "{said}");
    let (_, remains) = said.split_once("What remains elsewhere:").unwrap();
    holds(
        remains,
        &["The earlier search index still holds words of it, if"],
    );
}

#[test]
fn a_page_that_is_renamed_and_names_less_after_a_cut_is_said_to_stay() {
    let made = Made::new(&[]);
    assert_eq!(made.run("letter", "letter", Some("noted")).1, None);
    let old = std::fs::read_to_string(made.page("evidence/letter.md")).unwrap();
    let new: Vec<&str> = (old.lines())
        .filter(|line| !line.starts_with("text: "))
        .collect();
    std::fs::write(made.page("evidence/other.md"), new.join("\n")).unwrap();
    std::fs::remove_file(made.page("evidence/letter.md")).unwrap();
    made.commit();
    std::fs::write(made.beside("fails"), "").unwrap();
    let (said, code) = made.run("letter", "", None);
    assert_eq!(code, Some(1), "{said}");
    holds(
        &said,
        &[
            "Its page is not at evidence/letter.md any more.",
            "They stay:\n  evidence/other.md",
            "may now be evidence/other.md, which stays",
        ],
    );
    assert!(!said.contains("page is deleted"), "{said}");
    std::fs::remove_file(made.beside("fails")).unwrap();
    let (said, code) = made.run("letter", "", None);
    assert_eq!(code, Some(0), "{said}");
    holds(
        &said,
        &["but for the files that stay", "The page evidence/other.md"],
    );
    assert!(made.page("evidence/other.md").exists() && made.stored(BLOB_HASH, "txt").exists());
}
