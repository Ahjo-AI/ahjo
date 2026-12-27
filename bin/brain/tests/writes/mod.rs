//! The commands that change pages. What they do with files that somebody else
//! changes meanwhile is tested where it is done, in the engine.

use std::io::Write;
use std::process::Stdio;

use super::corpus::GOOD;
use super::{Home, NOTE, Ran, Serving, holds, in_git};

const HULL: &str = "knowledge/boats/hull.md";
const CARE: &str = "knowledge/boats/boat-care.md";

/// A command given `text` as its input.
fn given(home: &Home, args: &[&str], text: &str) -> Ran {
    let mut child = (home.command(args))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // One that is refused at once may never read it.
    let _ = child.stdin.take().unwrap().write_all(text.as_bytes());
    let done = child.wait_with_output().unwrap();
    (
        String::from_utf8(done.stdout).unwrap(),
        String::from_utf8(done.stderr).unwrap(),
        done.status.code().unwrap(),
    )
}

fn version(home: &Home, page: &str) -> String {
    home.json(&["show", page])["version"]
        .as_str()
        .unwrap()
        .into()
}

fn text(home: &Home, path: &str) -> String {
    std::fs::read_to_string(home.pages().join(path)).unwrap()
}

fn started() -> (Home, Serving) {
    let home = in_git(GOOD);
    let serving = home.serve();
    (home, serving)
}

/// `args` are refused with `code`, saying `says`, and nothing changes.
#[track_caller]
fn refused(home: &Home, args: &[&str], input: &str, code: i32, says: &[&str]) -> String {
    let before = (
        home.git(&["rev-parse", "HEAD"]),
        home.git(&["status", "--porcelain"]),
    );
    let (out, err, was) = given(home, args, input);
    assert_eq!((out.as_str(), was), ("", code), "{args:?}: {err}");
    holds(&err, says);
    let after = (
        home.git(&["rev-parse", "HEAD"]),
        home.git(&["status", "--porcelain"]),
    );
    assert_eq!(before, after, "{args:?}");
    err
}

/// As Ahjo Desk writes an answer's page, the first time and after.
#[test]
fn a_page_is_written_whether_it_is_there_or_not() {
    let (home, _serving) = started();
    for words in ["Oak.\n", "Ash.\n"] {
        let page = format!("{NOTE}\n{words}");
        let args = ["write", CARE, "-m", "x", "--new", "--replace"];
        let (_, err, code) = given(&home, &args, &page);
        assert_eq!((err.as_str(), code), ("", 0));
        assert_eq!(text(&home, CARE), page);
    }
}

#[test]
fn a_page_is_written_from_the_version_its_writer_read() {
    let (home, _serving) = started();
    let care = format!("{NOTE}\nScrub the planks in spring.  \n\n");
    let write = |guard: &[&'static str], text: &str| {
        given(
            &home,
            &[&["write", CARE, "-m", "Boat care"], guard].concat(),
            text,
        )
    };
    refused(&home, &["write", CARE, "-m", "x"], &care, 1, &["--new"]);
    refused(
        &home,
        &["write", CARE, "-m", "x", "--replace"],
        &care,
        1,
        &["no page"],
    );
    let (out, err, code) = write(&["--new"], &care);
    assert_eq!((err.as_str(), code), ("", 0));
    let first = version(&home, "boat-care");
    holds(
        &out,
        &[
            &format!("wrote {CARE} in commit "),
            &format!("version {first}\n"),
        ],
    );
    // Byte for byte, in one commit of its own, and found.
    assert_eq!(text(&home, CARE), care);
    let last = ["show", "--name-only", "--format=%s", "HEAD"];
    assert_eq!(home.git(&last), format!("Boat care\n\n{CARE}\n"));
    holds(&home.brain(&["search", "scrub planks"]), &[CARE]);
    holds(
        &home.brain(&["show", "boat-care"]),
        &[&format!("version {first}\n")],
    );

    let more = format!("{care}More.\n");
    let args = |guard: &'static str| ["write", CARE, "-m", "x", guard];
    let said = refused(&home, &args("--new"), &more, 1, &["exists", "whole"]);
    assert!(!said.contains(&first), "{said}");
    let said = refused(&home, &args("--json")[..4], &more, 1, &["exists", "whole"]);
    assert!(!said.contains(&first), "{said}");
    let said = refused(
        &home,
        &["write", CARE, "-m", "x", "--base", "000000000000"],
        &more,
        1,
        &["changed since the version 000000000000", "whole"],
    );
    assert!(!said.contains(&first), "{said}");
    refused(
        &home,
        &["write", CARE, "-m", "x", "--base", &first[..6]],
        &more,
        1,
        &["changed since"],
    );
    refused(
        &home,
        &["write", CARE, "-m", "x", "--replace", "--base", &first],
        &more,
        2,
        &["say one of"],
    );
    let file = home.dir.path().join("more.md");
    std::fs::write(&file, &more).unwrap();
    let file = file.to_str().unwrap();
    let from = [
        "write", CARE, "-m", "More", "--base", &first, "--file", file,
    ];
    let done = home.json(&from);
    assert_eq!(done["version"], version(&home, "boat-care"));
    assert_eq!(done["commit"], home.git(&["rev-parse", "HEAD"]).trim());
    // A retry of what landed changes nothing, whatever it was made from.
    let again = home.brain(&from);
    holds(&again, &[&format!("nothing to change in {CARE}\n")]);

    // What the check refuses is never there.
    let bare = "knowledge/boats/bare.md";
    let (out, err, code) = given(
        &home,
        &["write", bare, "-m", "x", "--new"],
        "# Bare\n\n[[nowhere]]\n",
    );
    assert_eq!((out.as_str(), code), ("", 1));
    holds(
        &err,
        &[
            "nothing was changed",
            "broken link [[nowhere]]",
            "missing summary",
        ],
    );
    assert!(!home.pages().join(bare).exists());
    for wrong in [
        "../outside.md",
        "knowledge/.git/x.md",
        "loose/x.md",
        "knowledge/x.txt",
        "/etc/x.md",
    ] {
        refused(&home, &["write", wrong, "-m", "x", "--new"], &care, 2, &[]);
    }
    assert_eq!(home.git(&["status", "--porcelain"]), "");
}

#[test]
fn an_edit_replaces_what_is_there_exactly_once() {
    let (home, _serving) = started();
    let before = text(&home, HULL);
    let edit = |edits: &[&'static str]| {
        let args: Vec<&str> = (edits.chunks(2))
            .flat_map(|edit| ["--old", edit[0], "--new", edit[1]])
            .collect();
        home.run(&[&["edit", "hull", "-m", "Rounder"][..], &args].concat())
    };
    for (old, count) in [("absent words", 0), ("the", 1), ("a", 2)] {
        let count_of = before.matches(old).count();
        assert!(if count == 2 {
            count_of > 1
        } else {
            count_of == count
        });
        if count != 1 {
            let (_, err, code) = edit(&["Round", "Flat", old, "x"]);
            assert_eq!(code, 1);
            holds(&err, &["edit 2: ", "exactly once"]);
            let (_, err, code) = edit(&[old, "x"]);
            assert_eq!(code, 1);
            holds(&err, &["edit 1: ", "exactly once"]);
        }
    }
    // One that would change nothing says nothing of the page (ahjo-royf).
    let same = |page: &str, old: &str| {
        let args = ["edit", page, "-m", "x", "--old", old, "--new", old];
        let (_, err, code) = home.run(&args);
        assert_ne!(code, 0);
        holds(&err, &["edit 1: its old and new text are the same"]);
        err
    };
    let said = same("hull", "Round");
    assert_eq!(same("hull", "absent words"), said);
    assert_eq!(same("no such page", "Round"), said);
    assert_eq!(text(&home, HULL), before);
    let (out, err, code) = edit(&["Round", "Nearly round", "Nearly", "Almost"]);
    assert_eq!((err.as_str(), code), ("", 0));
    holds(&out, &[&format!("edited {HULL} in commit ")]);
    assert_eq!(text(&home, HULL), before.replace("Round", "Almost round"));
    assert_eq!(home.git(&["log", "-1", "--format=%s"]), "Rounder\n");

    // Another's edit that is not committed is theirs.
    home.write(HULL, &format!("{before}Unsaved.\n"));
    for args in [
        &["edit", "hull", "-m", "x", "--old", "Unsaved", "--new", "x"][..],
        &["write", HULL, "-m", "x", "--replace"],
        &["delete", "hull", "-m", "x", "--base", "000000000000"],
    ] {
        refused(&home, args, NOTE, 1, &[HULL, "not committed"]);
    }
}

#[test]
fn a_page_is_deleted_once_nothing_links_to_it() {
    let (home, _serving) = started();
    let base = version(&home, "hull");
    let delete =
        |page: &'static str, base: &'static str| vec!["delete", page, "-m", "Gone", "--base", base];
    refused(&home, &delete("hull", "")[..4], "", 1, &["exists", "whole"]);
    refused(
        &home,
        &delete("hull", "000000000000"),
        "",
        1,
        &["has changed"],
    );
    refused(&home, &delete("nowhere", "x"), "", 1, &["nowhere"]);
    refused(
        &home,
        &["delete", "hull", "-m", "x", "--base", &base],
        "",
        1,
        &["broken link [[hull]] in knowledge/boats/boats.md"],
    );
    let path = "knowledge/crew/alone.md";
    given(&home, &["write", path, "-m", "x", "--new"], NOTE);
    let base = version(&home, "alone");
    let out = home.brain(&["delete", "alone", "-m", "Gone", "--base", &base]);
    holds(&out, &[&format!("deleted {path} in commit ")]);
    assert!(!home.pages().join(path).exists());
    let last = home.git(&["show", "--name-status", "--format=%s", "HEAD"]);
    assert_eq!(last, format!("Gone\n\nD\t{path}\n"));
    assert_eq!(home.run(&["show", "alone"]).2, 1);
    // Its versions are still there by its path.
    let listed = home.json(&["history", path]);
    assert_eq!(listed["versions"].as_array().unwrap().len(), 2);
    let first = listed["versions"][1]["commit"].as_str().unwrap();
    assert_eq!(home.brain(&["history", path, "--at", &first[..10]]), NOTE);
    let gone = listed["versions"][0]["commit"].as_str().unwrap();
    holds(&home.run(&["history", path, "--at", gone]).1, &["deleted"]);
}

const KNOTS: &str = "knowledge/rigging/knots.md";
const GUIDE: &str = "knowledge/crew/knot-guide.md";
const RIGGING: &str = "knowledge/rigging/rigging.md";
const SAID: &str = "evidence/notes/knots-said.md";

#[test]
fn a_page_moves_with_every_link_to_it_in_one_commit() {
    let home = in_git(GOOD);
    home.write(
        RIGGING,
        "---\nkind: topic\nsummary: \"Rigging\"\nfacets: [craft]\n---\n# Rigging\n\n\
         See [[knots]], [[knots|the knots page]], [[knots#Bowline]] and [the list](knots.md#bowline).\n\n\
         Syntax: `[[knots]]`.\n\n```\n[[knots]]\n```\n",
    );
    home.write(
        KNOTS,
        "---\nkind: note\nsummary: \"Knots worth knowing\"\nentity: concept\n---\n# Knots\n\n\
         Part of [[rigging]] ([up](rigging.md)); this is [[knots]], also [[crew]].\n\n\
         The bowline makes a fixed loop at the end of a line, and a reef knot ties two lines.\n",
    );
    home.write(
        SAID,
        "---\nkind: user-note\nsummary: \"Bowline first\"\nabout: [\"[[knots]]\"]\n---\n# Said\n\n\
         Picked [[ knots ]] and [the page](../../knowledge/rigging/knots.md).\n",
    );
    home.git(&["add", "-A"]);
    home.git(&["commit", "-q", "-m", "rigging"]);
    let _serving = home.serve();
    let checked = home.check(&[]);
    let base = version(&home, "knots");
    let to = |to: &'static str| ["move", "knots", to, "-m", "Knots join the crew", "--base"];
    let with = |args: [&'static str; 6], base: &'static str| [&args[..], &[base]].concat();
    refused(&home, &to(GUIDE)[..5], "", 1, &["exists", "whole"]);
    refused(
        &home,
        &with(to(GUIDE), "000000000000"),
        "",
        1,
        &["has changed"],
    );
    let from_it = |path: &'static str| {
        let mut args: Vec<String> = to(path).iter().map(|arg| (*arg).to_owned()).collect();
        args.push(base.clone());
        args
    };
    for (path, code, says) in [
        (HULL, 1, "exists"),
        ("loose/knots.md", 2, "no place for a page"),
        (
            "projects/raft/knots.md",
            2,
            "only the page project-{folder}.md",
        ),
        (KNOTS, 2, "is there already"),
        ("knowledge/boats/crew.md", 1, "duplicate slug crew"),
    ] {
        let args = from_it(path);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        refused(&home, &args, "", code, &[says]);
    }
    assert!(!home.pages().join("knowledge/boats/crew.md").exists());
    let (knots, rigging, said) = (text(&home, KNOTS), text(&home, RIGGING), text(&home, SAID));
    let args = from_it(GUIDE);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    for (path, now) in [(KNOTS, &knots), (RIGGING, &rigging)] {
        home.write(path, &format!("{now}unsaved\n"));
        refused(&home, &args, "", 1, &[path, "not committed"]);
        home.write(path, now);
    }

    let parent = home.git(&["rev-parse", "HEAD"]);
    let done = home.json(&args);
    assert_eq!(done["problems"], serde_json::json!([]));
    assert_eq!(
        done["relinked"],
        serde_json::json!([
            {"path": GUIDE, "links": 2},
            {"path": SAID, "links": 3},
            {"path": RIGGING, "links": 4},
        ])
    );
    assert_eq!(home.git(&["rev-parse", "HEAD~1"]), parent);
    let mut files = [KNOTS, GUIDE, RIGGING, SAID];
    files.sort_unstable();
    let changed = home.git(&["diff", "--no-renames", "--name-only", "HEAD~1", "HEAD"]);
    assert_eq!(changed.lines().collect::<Vec<_>>(), files);
    assert_eq!(home.git(&["status", "--porcelain"]), "");
    assert!(!home.pages().join(KNOTS).exists());
    assert_eq!(
        text(&home, RIGGING),
        rigging.replace(
            "[[knots]], [[knots|the knots page]], [[knots#Bowline]] and [the list](knots.md#bowline)",
            "[[knot-guide]], [[knot-guide|the knots page]], [[knot-guide#Bowline]] and \
             [the list](../crew/knot-guide.md#bowline)"
        )
    );
    assert_eq!(
        text(&home, SAID),
        (said.replace("[[ knots ]]", "[[knot-guide]]"))
            .replace("[[knots]]", "[[knot-guide]]")
            .replace("rigging/knots.md", "crew/knot-guide.md")
    );
    assert_eq!(
        text(&home, GUIDE),
        (knots.replace("(rigging.md)", "(../rigging/rigging.md)"))
            .replace("[[knots]]", "[[knot-guide]]")
    );
    assert_eq!(home.check(&[]), checked);

    // Its history goes on from where it was.
    let listed = home.json(&["history", "knot-guide"]);
    let of = |at: usize, field: &str| listed["versions"][at][field].as_str().unwrap().to_owned();
    assert_eq!(listed["versions"].as_array().unwrap().len(), 2);
    assert_eq!((of(0, "path"), of(1, "path")), (GUIDE.into(), KNOTS.into()));
    let said = home.brain(&["history", "knot-guide"]);
    holds(
        &said,
        &[
            "Robin  Knots join the crew\n",
            &format!("before that it was {KNOTS}\n"),
        ],
    );
    let old = home.brain(&["history", "knot-guide", "--at", &of(1, "commit")]);
    assert_eq!(old, knots);
    assert_eq!(home.run(&["history", "knot-guide", "--at", "nothex"]).2, 2);
    assert_eq!(home.run(&["history", "knot-guide", "--limit", "0"]).2, 2);
}

#[test]
fn a_new_page_starts_as_its_kind_says_and_is_the_writers_to_commit() {
    let (home, _serving) = started();
    let path = home.brain(&[
        "new",
        "note",
        "boats",
        "Höyläys: the \"slow\" way",
        "--aliases",
        "planing, shaving",
        "--expires",
        "2099-01-01",
    ]);
    let file = home.pages().join("knowledge/boats/hoylays-the-slow-way.md");
    assert_eq!(path.trim_end(), file.to_str().unwrap());
    let made = std::fs::read_to_string(&file).unwrap();
    holds(
        &made,
        &[
            "kind: note\n",
            "TODO one-line summary",
            "planing",
            "2099-01-01",
            "# Höyläys: the \"slow\" way\n",
        ],
    );
    let status = home.git(&["status", "--porcelain"]);
    assert_eq!(status, "?? knowledge/boats/hoylays-the-slow-way.md\n");
    let commit = |path: &str| home.run(&["commit", "-m", "x", path]);
    holds(
        &commit("knowledge/boats/hoylays-the-slow-way.md").1,
        &["missing summary"],
    );

    // A subject's own page has its name, and a second of a title a number.
    let made = home.json(&[
        "new",
        "topic",
        "tar",
        "On tar",
        "--summary",
        "Tar",
        "--facets",
        "craft",
    ]);
    assert_eq!(made["path"], "knowledge/tar/tar.md");
    holds(
        &text(&home, "knowledge/tar/tar.md"),
        &["# On tar\n\n## Open questions\n"],
    );
    assert_eq!(commit("knowledge/tar/tar.md").2, 0);
    for expected in ["knowledge/tar/on-tar.md", "knowledge/tar/on-tar-2.md"] {
        assert_eq!(
            home.json(&["new", "note", "tar", "On tar"])["path"],
            expected
        );
    }
    for wrong in [
        &["new", "poem", "tar", "x"][..],
        &["new", "note", "../..", "x"],
        &["new", "note", "tar", "!"],
        &["new", "note", "tar", "x", "--expires", "soon"],
    ] {
        assert_eq!(home.run(wrong).2, 2, "{wrong:?}");
    }
}

#[test]
fn a_source_is_stored_once_and_its_page_says_what_it_is() {
    let (home, _serving) = started();
    let data = home.dir.path().join("found");
    std::fs::create_dir_all(data.join("deep")).unwrap();
    std::fs::write(data.join("deep/a.txt"), "a").unwrap();
    std::fs::write(data.join("Letter.TXT"), "The mast is sprucewood.\n").unwrap();
    let letter = data.join("Letter.TXT");
    let add =
        |target: &str, more: &[&str]| home.json(&[&["add-source", "crew", target], more].concat());
    let store = home.config().join("data/sources/sha256");
    let stored = || -> Vec<String> {
        let shelves = std::fs::read_dir(&store).unwrap().flatten();
        (shelves.filter(|shelf| shelf.path().is_dir()))
            .flat_map(|shelf| std::fs::read_dir(shelf.path()).unwrap().flatten())
            .map(|file| file.file_name().to_string_lossy().into_owned())
            .collect()
    };

    let made = add(letter.to_str().unwrap(), &["--summary", "A letter"]);
    let path = "evidence/sources/crew/letter-txt.md";
    assert_eq!(
        (made["path"].as_str(), made["was_there"].as_bool()),
        (Some(path), Some(false))
    );
    holds(
        &text(&home, path),
        &[
            "kind: source\n",
            "stored: blob\n",
            ".txt\"\n",
            "bytes: 24\n",
            "# Letter.TXT\n",
        ],
    );
    let names = stored();
    assert_eq!(names.len(), 1);
    let blob = store.join(&names[0][..2]).join(&names[0]);
    assert!(std::fs::metadata(&blob).unwrap().permissions().readonly());
    assert_eq!(
        home.brain(&["commit", "-m", "x", path]),
        "committed 1 file(s)\n"
    );
    // Words only in the file find its page.
    holds(&home.brain(&["search", "sprucewood"]), &[path]);
    // The same bytes by another name are the same source.
    let copy = data.join("copy.md");
    std::fs::copy(&letter, &copy).unwrap();
    let again = add(copy.to_str().unwrap(), &[]);
    assert_eq!(
        (again["path"].as_str(), again["was_there"].as_bool()),
        (Some(path), Some(true))
    );
    assert_eq!(stored().len(), 1);
    std::fs::remove_file(&copy).unwrap();

    // A folder is named where it is, with a list of what was in it.
    let made = add(data.to_str().unwrap(), &["--title", "The find"]);
    let page = text(&home, made["path"].as_str().unwrap());
    holds(
        &page,
        &[
            "stored: external\n",
            "files: 2\n",
            "bytes: 25\n",
            "manifest_sha256: ",
        ],
    );
    let names = stored();
    let list = names
        .iter()
        .find(|name| name.ends_with(".manifest.tsv"))
        .unwrap();
    holds(&page, &[list]);
    let list = std::fs::read_to_string(store.join(&list[..2]).join(list)).unwrap();
    assert_eq!(list, "24\tLetter.TXT\n1\tdeep/a.txt\n");

    // A file that is only named is not copied, and is also one source.
    std::fs::write(data.join("big.bin"), "not copied").unwrap();
    let big = data.join("big.bin");
    let big = big.to_str().unwrap();
    let made = add(big, &["--external"]);
    holds(
        &text(&home, made["path"].as_str().unwrap()),
        &["stored: external\n", "sha256: "],
    );
    assert_eq!(
        (
            add(big, &["--external"])["was_there"].as_bool(),
            stored().len()
        ),
        (Some(true), 2)
    );
    let made = add("https://far.example/logs/", &[]);
    holds(
        &text(&home, made["path"].as_str().unwrap()),
        &["stored: url\n", "https://far.example/logs/"],
    );
    assert_eq!(home.run(&["add-source", "crew", "nowhere.txt"]).2, 2);
}

#[test]
fn a_late_save_is_shown_until_it_is_discarded() {
    let (home, _serving) = started();
    let mut open = (std::fs::OpenOptions::new().append(true))
        .open(home.pages().join(HULL))
        .unwrap();
    home.brain(&["edit", "hull", "-m", "x", "--old", "Round", "--new", "Flat"]);
    holds(
        &home.brain(&["kept"]),
        &["1 other file(s)", "as they were committed"],
    );
    open.write_all(b"Late.\n").unwrap();
    let kept = home.json(&["kept"]);
    let (edit, others) = (&kept["edits"][0], &kept["others"]);
    assert_eq!(
        (edit["path"].as_str(), others.as_u64()),
        (Some(HULL), Some(0))
    );
    let file = edit["file"].as_str().unwrap();
    holds(
        &std::fs::read_to_string(file).unwrap(),
        &["Round", "Late.\n"],
    );
    let id = edit["id"].as_str().unwrap();
    let said = home.brain(&["kept"]);
    holds(&said, &[HULL, file, &format!("brain kept --discard {id}")]);
    assert_eq!(
        home.brain(&["kept", "--clear"]),
        "removed 0 file(s), 0 bytes\n"
    );
    assert_eq!(home.run(&["kept", "--discard", "nothing"]).2, 1);
    holds(
        &home.brain(&["kept", "--discard", id]),
        &["removed 1 file(s)"],
    );
    assert_eq!(home.brain(&["kept"]), "no other file is kept\n");
    assert_eq!(home.run(&["settle", "nothing", "--undo"]).2, 1);
}

/// A failed push is said by every command that commits, by brain status and
/// by the server's own health, until one succeeds.
#[test]
fn a_push_that_did_not_happen_is_said_until_one_does() {
    let home = in_git(GOOD);
    let at = |name: &str| home.dir.path().join(name).to_str().unwrap().to_owned();
    let (remote, away, other) = (at("remote"), at("away"), at("other"));
    home.git(&["init", "-q", "--bare", "-b", "main", &remote]);
    home.git(&["branch", "-M", "main"]);
    home.git(&["remote", "add", "origin", &remote]);
    home.git(&["push", "-q", "-u", "origin", "main"]);
    home.git(&["clone", "-q", &remote, &other]);
    let pushed = || home.git(&["--git-dir", &remote, "rev-parse", "main"]);
    let edit = |old: &str, new: &str, is_local: bool| {
        let mut command = home.command(&["edit", "hull", "-m", "x", "--old", old, "--new", new]);
        if is_local {
            command.env("BRAIN_NO_SYNC", "1");
        }
        let (out, err, code) = super::ran(command);
        assert_eq!((code, err.as_str()), (0, ""), "{out}");
        out
    };
    let until = |what: &str, is_so: &dyn Fn() -> bool| {
        let began = std::time::Instant::now();
        while !is_so() {
            assert!(began.elapsed() < super::PATIENCE, "{what}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    let _serving = home.serve();
    // These tests have no model, which is said as long as it is so.
    let said = "Questions are answered by their words alone";
    until("the missing model is said", &|| {
        home.brain(&["status"]).starts_with(said)
    });
    let no_model = home.brain(&["status"]);
    assert_eq!(no_model.lines().count(), 1, "{no_model}");

    // A commit that is not to be pushed is not, and nothing is said of it.
    let first = pushed();
    edit("Round", "Flat", true);
    assert_eq!(home.brain(&["status"]), no_model);
    assert_eq!(pushed(), first);

    std::fs::rename(&remote, &away).unwrap();
    edit("Flat", "Broad", false);
    until("the failed push is said", &|| {
        home.brain(&["status"]).contains("not pushed since 2")
    });
    let status = home.json(&["status"]);
    assert_eq!(status["unpushed"]["behind"], false);
    holds(
        &edit("Broad", "Long", true),
        &["hull", "not pushed since 2"],
    );
    let health = home.health();
    let needs = health["needs"][0].as_str().unwrap();
    holds(needs, &["not pushed since 2"]);

    // Back, and with a commit that this machine does not have. It is
    // pushed while the remote is away, so the server's retry, which
    // starts once it is back, never races it for the branch.
    let theirs = [
        &[
            "-C",
            &other,
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "theirs",
        ][..],
        &["-C", &other, "push", "-q", &away, "main"],
    ];
    for args in theirs {
        home.git(args);
    }
    std::fs::rename(&away, &remote).unwrap();
    edit("Long", "Wide", false);
    until("being behind is said", &|| {
        home.brain(&["status"]).contains("run brain pull")
    });
    assert_eq!(home.brain(&["pull"]), "pulled 2 commit(s)\n");
    assert_eq!(home.brain(&["status"]), no_model);
    assert_eq!(
        home.health()["needs"],
        serde_json::json!([no_model.trim_end()])
    );
    assert_eq!(pushed(), home.git(&["rev-parse", "HEAD"]));
    assert_eq!(home.brain(&["pull"]), "nothing new on the remote\n");
}

/// A lock that a killed Git left on the remote's branch is said by brain
/// status, and a pull that waits for a silent
/// remote does not hold up the server's stop.
#[cfg(unix)]
#[test]
fn a_lock_that_stays_is_said_and_a_stop_ends_a_pull() {
    let home = in_git(GOOD);
    let remote = home.dir.path().join("remote");
    let remote = remote.to_str().unwrap();
    home.git(&["init", "-q", "--bare", "-b", "main", remote]);
    home.git(&["remote", "add", "origin", remote]);
    home.git(&["push", "-q", "-u", "origin", "main"]);
    let lock = home.pages().join(".git/refs/remotes/origin/main.lock");
    let mut serving = home.serve();
    let ago = std::time::SystemTime::now() - std::time::Duration::from_secs(600);
    let left = std::fs::File::create(&lock).unwrap();
    left.set_modified(ago).unwrap();
    home.brain(&["edit", "hull", "-m", "x", "--old", "Round", "--new", "Flat"]);
    let began = std::time::Instant::now();
    let until = |what: &str, is_so: &dyn Fn() -> bool| {
        while !is_so() {
            assert!(began.elapsed() < super::PATIENCE, "{what}");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    };
    let names = "refs/remotes/origin/main.lock has been there since";
    until("the lock is said", &|| {
        home.brain(&["status"]).contains(names)
    });
    let status = home.json(&["status"]);
    holds(status["lock_fault"].as_str().unwrap(), &[names]);
    std::fs::remove_file(&lock).unwrap();
    assert!(!home.brain(&["status"]).contains(names));
    let lock = home.pages().join(".git/objects/maintenance.lock");
    let left = std::fs::File::create(&lock).unwrap();
    left.set_modified(ago - std::time::Duration::from_secs(12 * 60 * 60))
        .unwrap();
    drop(left);
    let names = "objects/maintenance.lock has been there since";
    holds(&home.brain(&["status"]), &[names]);
    let status = home.json(&["status"]);
    holds(status["maintenance_fault"].as_str().unwrap(), &[names]);
    std::fs::remove_file(&lock).unwrap();
    assert!(!home.brain(&["status"]).contains(names));

    let asked = home.dir.path().join("asked");
    let silent = format!(
        "touch '{0}'; while [ -e '{0}' ]; do sleep 0.1; done; :",
        asked.display()
    );
    home.git(&["config", "remote.origin.uploadpack", &silent]);
    let pull = (home.command(&["pull"]))
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    until("the remote is asked", &|| asked.exists());
    let server = serving.0.id().to_string();
    let told = std::process::Command::new("kill").arg(&server).status();
    assert!(told.unwrap().success());
    let pull = pull.wait_with_output().unwrap();
    assert!(!pull.status.success());
    holds(
        &String::from_utf8_lossy(&pull.stderr),
        &["nothing was pulled", "server stopped"],
    );
    assert!(serving.0.wait().unwrap().success());
}
