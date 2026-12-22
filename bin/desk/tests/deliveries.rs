//! What the desk passes on: to an ask's Bead, to a brain, and to whoever
//! watches for answers; with fakes of `bd` and `brain`.
#![cfg(unix)]

mod home;

use ahjo_core::connection::{ConnectionCreate, ConnectionEdit};
use ahjo_desk_contract::Target;
use ahjo_desk_engine::{Desk, Store};
use home::{Home, Serving};

const LAMPS: &str = "[desk]\nuser = \"Robin\"\n\
    [desk.desks.lamps]\nname = \"Lamps\"\nprefix = \"L\"\nrepo = \"~\"\n";

/// A desk whose repo, the home itself, has a Beads store with lamps-1 and lamps-2 in it.
fn lamps(more: &str) -> Home {
    let home = Home::new(&format!("{LAMPS}{more}"));
    home.file(".beads/here", "");
    home.beads(&["lamps-1", "lamps-2"]);
    home
}

fn ask(home: &Home, bead: &str, more: &[&str]) {
    let words = ["ask", "--bead", bead, "--title", "Which wood?"];
    let options = ["--option", "Oak — it lasts", "--option", "Ash"];
    home.desk(&[&words, more, &options].concat());
}

fn read(home: &Home, path: &str) -> String {
    std::fs::read_to_string(home.dir.path().join(path)).unwrap_or_default()
}

fn has(home: &Home, path: &str) -> bool {
    home.dir.path().join(path).exists()
}

fn health(home: &Home) -> String {
    use std::io::{Read, Write};
    let at = read(home, ".config/ahjo/desk/data/listen");
    let mut server = std::net::TcpStream::connect(at.trim()).unwrap();
    let head = format!(
        "GET /api/health HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n\r\n",
        at.trim()
    );
    server.write_all(head.as_bytes()).unwrap();
    let mut said = String::new();
    server.read_to_string(&mut said).unwrap();
    said
}

/// Has everything that waits fail until it is parked, as it would be after
/// most of a day, while the desk is stopped.
fn park(home: &Home, server: Serving) {
    drop(server);
    let lamps = Desk {
        key: "lamps".into(),
        name: "Lamps".into(),
        prefix: "L".into(),
        first: 1,
        jobs: None,
        tells_beads: true,
        tells_brain: true,
        brain_not_for_chats: false,
        not_for_chats: false,
    };
    let store = Store::open(&home.config().join("data"), vec![lamps]).unwrap();
    for to in [Target::Bead, Target::Brain] {
        while let Some(it) = store.due(to, i64::MAX / 2, |_, _| true).unwrap() {
            store.put_off(&it, 0, "no room").unwrap();
        }
    }
}

#[test]
fn a_bead_is_told_once_of_an_answer_also_when_the_desk_ends_meanwhile() {
    let home = lamps("");
    let server = home.serve();
    ask(&home, "lamps-1", &[]);
    ask(&home, "lamps-1", &[]);
    home.until("both are marked", || {
        (["needs-robin", "ask-L1", "ask-L2"].iter())
            .all(|label| has(&home, &format!("beads/lamps-1/{label}")))
    });

    home.file("bd-kills", "");
    // The desk may end before it has said that the answer is stored.
    home.run(&[
        "answer",
        "L1",
        "--pick",
        "Oak",
        "--comment",
        "Not \"Ash\"\n-f",
    ]);
    home.until("bd ended the desk", || !has(&home, "bd-kills"));
    drop(server);
    let _server = home.serve();
    home.until("L1 is no longer open", || {
        !has(&home, "beads/lamps-1/ask-L1")
    });
    assert_eq!(
        read(&home, "beads/lamps-1/comments"),
        "L1 Robin: picked Oak — \"Not \"Ash\"\n-f\" (desk show L1) [desk:L1:3]\n"
    );
    // The other is still to be answered.
    assert!(has(&home, "beads/lamps-1/needs-robin"));
    home.desk(&["withdraw", "L2"]);
    home.until("nothing is open", || {
        !has(&home, "beads/lamps-1/needs-robin") && !has(&home, "beads/lamps-1/ask-L2")
    });
    assert!(!has(&home, "beads/lamps-1/status"));
}

#[test]
fn an_ask_on_a_bead_its_store_does_not_hold_is_not_posted() {
    let home = lamps("stores = { oil = \"~/oil\", oil-can = \"~/cans\" }\n");
    let _server = home.serve();
    for bead in ["lamps-9", "oil-1"] {
        let (out, err, code) = home.run(&["ask", "--bead", bead, "--title", "Which?"]);
        assert_eq!((out.as_str(), code), ("", 1));
        assert!(err.contains("nothing was posted"), "{err}");
        assert!(err.contains(bead), "{err}");
    }
    assert_eq!(home.desk(&["list"]), "\n");
    // A store that cannot be read says nothing of what it holds.
    home.file("bd-fails", "the database is locked\n");
    let (out, err, code) = home.run(&["ask", "--bead", "lamps-1", "--title", "Which?"]);
    assert_eq!((out.as_str(), code), ("", 1));
    assert!(
        err.contains("could not be read") && err.contains("the database is locked"),
        "{err}"
    );
    assert!(!err.contains("is not in the Beads store"), "{err}");
    assert_eq!(home.desk(&["list"]), "\n");
    std::fs::remove_file(home.dir.path().join("bd-fails")).unwrap();
    // One that was busy for a moment is read again.
    home.file("bd-fails-once", "the database is locked\n");
    ask(&home, "lamps-1", &[]);
    assert!(!has(&home, "bd-fails-once"));
    // The longest name a Bead starts with says where it is.
    home.beads(&["oil-can-1"]);
    std::fs::create_dir(home.dir.path().join("cans")).unwrap();
    ask(&home, "oil-can-1", &[]);
}

#[test]
fn an_answer_is_stored_whatever_bd_does_and_what_is_parked_is_said_and_tried_on_request() {
    let home = lamps("");
    let server = home.serve();
    ask(&home, "lamps-1", &[]);
    ask(&home, "lamps-2", &[]);
    home.until("both are marked", || {
        has(&home, "beads/lamps-1/ask-L1") && has(&home, "beads/lamps-2/ask-L2")
    });
    home.file("bd-fails", "the database is locked\n");
    for id in ["L1", "L2"] {
        home.desk(&["answer", id, "--pick", "Oak"]);
        assert!(home.desk(&["show", id]).contains("picked Oak"));
    }
    let (out, err, code) = home.run(&["sync", "L1"]);
    assert_eq!(
        (out.as_str(), err.as_str(), code),
        (
            "",
            "desk: 1 delivery not made:\nL1 to its Bead lamps-1: bd failed: the database is locked\n",
            1
        )
    );
    // Still to be tried, which needs nobody.
    assert!(!health(&home).contains("L1"));

    park(&home, server);
    let server = home.serve();
    home.until("it says so", || {
        let health = health(&home);
        health.contains("L1 to its Bead lamps-1: no room") && health.contains("L2")
    });
    let (out, err, code) = home.run(&["list"]);
    assert_eq!((out.lines().count(), code), (2, 0));
    assert!(
        err.contains("no longer tried: L1 to its Bead lamps-1: no room"),
        "{err}"
    );

    std::fs::remove_file(home.dir.path().join("bd-fails")).unwrap();
    assert_eq!(
        home.desk(&["sync", "--drop", "L2"]),
        "1 delivery given up.\n"
    );
    assert_eq!(home.desk(&["sync"]), "Everything is delivered.\n");
    assert!(read(&home, "beads/lamps-1/comments").starts_with("L1 Robin: picked Oak"));
    assert_eq!(read(&home, "beads/lamps-2/comments"), "");
    assert!(!health(&home).contains("no longer tried"));
    drop(server);
}

/// A `brain` that keeps what it is given, and how it was run.
fn brain(home: &Home) {
    home.program(
        "brain",
        r#"if [ -e "$HOME/brain-fails" ]; then cat "$HOME/brain-fails" >&2; exit 1; fi
echo "$AHJO_BRAIN|$BRAIN_ROOT|$*" >> "$HOME/brain-runs"
if [ "$1" = write ]; then cat > "$HOME/page"; fi"#,
    );
}

#[test]
fn an_answered_ask_is_a_page_of_the_brain_the_desk_is_connected_to() {
    let more = "brain = { folder = \"evidence/lamps/\", facets = [\"lamps\"], \
                fields = { level = 2 }, redact = \"~/hide\" }\n";
    let home = lamps(more);
    home.file("hide", "# words that stay here\nsecret \\w+\n");
    brain(&home);
    let server = home.serve();
    ask(
        &home,
        "lamps-1",
        &["--question", "See [[woods]] and secret shed?"],
    );
    home.desk(&["answer", "L1", "--pick", "Oak", "--comment", "It lasts."]);
    let fails = |why: &str| {
        let (_, err, code) = home.run(&["record", "L1"]);
        assert_eq!(code, 1);
        assert!(err.contains(&format!("L1 to the brain: {why}")), "{err}");
    };
    fails("no Ahjo Brain is connected");

    home.file(
        ".config/ahjo/brain/main.toml",
        "[server]\ndata = \"data\"\nlisten = \"127.0.0.1:0\"\n",
    );
    let (product, instance) = ("brain".to_owned(), "main".to_owned());
    home.call(&ConnectionCreate {
        product: product.clone(),
        instance: instance.clone(),
    })
    .unwrap();
    home.file("brain-fails", "this page is refused\n");
    fails("brain failed: this page is refused");
    std::fs::remove_file(home.dir.path().join("brain-fails")).unwrap();
    assert_eq!(
        home.desk(&["record", "--answered"]),
        "1 brain page is written or unchanged.\n"
    );
    assert_eq!(
        read(&home, "brain-runs"),
        "main||write evidence/lamps/desk-lamps-l1.md -m desk: Robin's answers, L1 round 1 --replace\n"
    );
    let page = read(&home, "page");
    for part in [
        "---\nkind: note\nsummary: \"Lamps decision desk L1 (lamps-1), round 1, ",
        "Which wood? Robin picked A. Oak: \\\"It lasts.\\\"\"\nfacets: [lamps]\n\
         aliases: [L1, \"Lamps L1\"]\norigin: desk\nupdated: ",
        "\nlevel: 2\n---\n\n# L1: Which wood?\n",
        "**Question:** See \\[\\[woods]] and [redacted]?\n",
        "- A. Oak: it lasts\n- B. Ash\n",
        "**Robin:** picked **A. Oak**: \"It lasts.\"\n",
    ] {
        assert!(page.contains(part), "{part}\nis not in\n{page}");
    }

    // Off, it is as away.
    home.call(&ConnectionEdit {
        product,
        instance,
        on: false,
    })
    .unwrap();
    fails("no Ahjo Brain is connected");
    park(&home, server);
    let _server = home.serve();
    let (_, err, code) = home.run(&["list"]);
    assert!(
        code == 0 && err.contains("no longer tried: L1 to the brain: no room"),
        "{err}"
    );
}

#[test]
fn a_page_for_another_programs_brain_is_a_file_there_that_is_committed() {
    let home = lamps("brain = { folder = \"desk/lamps\", root = \"~/notes\" }\n");
    brain(&home);
    let _server = home.serve();
    ask(&home, "lamps-1", &[]);
    home.desk(&["answer", "L1", "--pick", "Ash"]);
    home.until("it is committed", || has(&home, "brain-runs"));
    let root = home.dir.path().join("notes");
    let runs = read(&home, "brain-runs");
    let wanted = format!(
        "|{}|commit -m desk: Robin's answers, L1 round 1 desk/lamps/desk-lamps-l1.md\n",
        root.display()
    );
    assert_eq!(runs, wanted);
    let page = read(&home, "notes/desk/lamps/desk-lamps-l1.md");
    assert!(page.contains("**Robin:** picked **B. Ash**"), "{page}");
}

#[test]
fn a_file_is_replaced_after_each_answer_and_after_nothing_else() {
    let home = Home::new("[desk]\nuser = \"Robin\"\n");
    let file = ".config/ahjo/desk/data/last-answer";
    let server = home.serve();
    for _ in 0..50 {
        ask(&home, "lamps-1", &[]);
    }
    assert!(!has(&home, file));
    std::thread::scope(|scope| {
        for lane in 0..5 {
            let home = &home;
            scope.spawn(move || {
                for at in 1..=10 {
                    let id = format!("Q{}", lane * 10 + at);
                    home.desk(&["answer", &id, "--pick", "Oak"]);
                }
            });
        }
    });
    home.until("the last of them is told", || {
        read(&home, file).ends_with(" 50\n")
    });
    // Whoever did not watch meanwhile finds all of them.
    assert_eq!(home.desk(&["inbox", "--as", "watcher"]).lines().count(), 50);
    assert_eq!(home.desk(&["inbox", "--as", "watcher"]).trim(), "");

    let told = read(&home, file);
    home.desk(&["reply", "Q1", "Done."]);
    home.desk(&["close", "Q1"]);
    ask(&home, "lamps-1", &[]);
    // This one's answer is told after all of those were seen.
    home.desk(&["answer", "Q51", "--pick", "Ash"]);
    home.until("the next is told", || read(&home, file) != told);
    assert!(read(&home, file).ends_with(" 51\n"));

    // Ended between storing an answer and telling of it.
    drop(server);
    let last = read(&home, file);
    home.file(file, &told);
    let _server = home.serve();
    home.until("it is told at the start", || read(&home, file) == last);
}

/// Each store has its own turn.
#[test]
fn a_store_that_does_not_answer_holds_up_no_other() {
    let home = lamps("stores = { oil = \"~/oil\" }\n");
    std::fs::create_dir(home.dir.path().join("oil")).unwrap();
    home.beads(&["oil-1"]);
    let _server = home.serve();
    ask(&home, "oil-1", &[]);
    ask(&home, "lamps-1", &[]);
    home.until("both are marked", || {
        has(&home, "beads/oil-1/ask-L1") && has(&home, "beads/lamps-1/ask-L2")
    });
    home.file("oil/bd-hangs", "");
    home.desk(&["answer", "L1", "--pick", "Oak"]);
    home.until("bd hangs", || has(&home, "oil/bd-hung"));
    home.desk(&["answer", "L2", "--pick", "Oak"]);
    home.until("the other is told", || !has(&home, "beads/lamps-1/ask-L2"));
    assert!(has(&home, "beads/oil-1/ask-L1"));
}

/// A hands job's Bead waited for it, so it is open again; once, though what
/// comes after that fails.
#[test]
fn a_bead_is_reopened_once() {
    let home = lamps("work = \"~\"\nhands = { check = [\"true\"] }\n");
    let _server = home.serve();
    for side in ["in", "out"] {
        std::fs::create_dir_all(home.dir.path().join("job").join(side)).unwrap();
    }
    let job = ["--kind", "hands", "--folder", "job"];
    home.desk(&[&["ask", "--bead", "lamps-1", "--title", "Cut it"], &job[..]].concat());
    home.file("comments-fail", "");
    home.desk(&[
        "answer",
        "L1",
        "--verdict",
        "send back",
        "--comment",
        "No saw.",
    ]);
    home.until("it was tried", || home.run(&["sync"]).2 == 1);
    assert_eq!(read(&home, "beads/lamps-1/status"), "open\n");
    std::fs::remove_file(home.dir.path().join("comments-fail")).unwrap();
    home.desk(&["sync"]);
    assert_eq!(read(&home, "beads/lamps-1/status"), "open\n");
    assert!(read(&home, "beads/lamps-1/comments").contains("No saw."));
}

/// Chats read Beads and the brain, so neither is told what a kept ask says:
/// also not of a round answered before a later one was marked.
#[test]
fn an_ask_kept_from_chats_has_no_page_and_its_bead_hears_only_that_it_is_answered() {
    let home = lamps("brain = { folder = \"evidence/lamps\" }\n");
    brain(&home);
    let _server = home.serve();
    ask(&home, "lamps-1", &["--not-for-chats"]);
    ask(&home, "lamps-2", &[]);
    ask(&home, "lamps-2", &[]);
    home.until("all are marked", || {
        has(&home, "beads/lamps-1/ask-L1") && has(&home, "beads/lamps-2/ask-L3")
    });
    home.file("bd-fails", "away\n");
    for id in ["L1", "L2", "L3"] {
        let words = ["--pick", "Oak", "--comment", "By the vault."];
        home.desk(&[&["answer", id][..], &words].concat());
    }
    // Answered, not yet passed on, and only then kept from chats.
    let round = ["ask", "--round", "L2", "--title", "And now?"];
    let said = home.desk(&[&round[..], &["--not-for-chats"]].concat());
    let stays = "the brain page evidence/lamps/desk-lamps-l2.md, the comments on the Bead lamps-2.";
    assert!(said.contains(stays), "{said}");
    let said = home.desk(&round);
    assert!(!said.contains("Kept from chats"), "said once: {said}");
    std::fs::remove_file(home.dir.path().join("bd-fails")).unwrap();
    home.file(
        ".config/ahjo/brain/main.toml",
        "[server]\ndata = \"data\"\nlisten = \"127.0.0.1:0\"\n",
    );
    let (product, instance) = ("brain".to_owned(), "main".to_owned());
    home.call(&ConnectionCreate { product, instance }).unwrap();

    assert_eq!(home.desk(&["sync"]), "Everything is delivered.\n");
    assert_eq!(
        home.desk(&["record", "--answered"]),
        "1 brain page is written or unchanged.\n"
    );
    let runs = read(&home, "brain-runs");
    assert!(runs.contains("desk-lamps-l3.md"), "{runs}");
    assert!(
        !runs.contains("-l1.md") && !runs.contains("-l2.md"),
        "{runs}"
    );
    let one = read(&home, "beads/lamps-1/comments");
    assert!(
        one.starts_with("L1 is answered, and kept from chats (desk show L1) [desk:L1:"),
        "{one}"
    );
    let two = read(&home, "beads/lamps-2/comments");
    assert!(two.contains("L2 is answered, and kept from chats"), "{two}");
    assert_eq!(two.matches("By the vault.").count(), 1, "L3's: {two}");
}

#[test]
fn the_bead_of_a_desk_kept_from_chats_hears_only_that_its_ask_is_answered() {
    let home = lamps("not_for_chats = true\n");
    let _server = home.serve();
    ask(&home, "lamps-1", &[]);
    home.desk(&["answer", "L1", "--pick", "Oak"]);
    home.until("it is told", || {
        !read(&home, "beads/lamps-1/comments").is_empty()
    });
    let said = read(&home, "beads/lamps-1/comments");
    assert!(
        said.starts_with("L1 is answered, and kept from chats"),
        "{said}"
    );
}

/// Its Bead is told no more than before: chats may read that.
#[test]
fn a_brain_kept_from_chats_has_the_pages_of_what_is_kept_from_them() {
    let brain_section =
        "brain = { folder = \"desk/lamps\", root = \"~/notes\", not_for_chats = true }\n";
    for (desk, flag) in [
        ("not_for_chats = true\n", None),
        ("", Some("--not-for-chats")),
    ] {
        let home = lamps(&format!("{desk}{brain_section}"));
        brain(&home);
        let _server = home.serve();
        ask(&home, "lamps-1", flag.as_slice());
        home.desk(&["answer", "L1", "--pick", "Oak"]);
        assert_eq!(home.desk(&["sync"]), "Everything is delivered.\n");
        let page = "notes/desk/lamps/desk-lamps-l1.md";
        assert!(read(&home, page).contains("picked **A. Oak**"), "{desk}");
        std::fs::remove_file(home.dir.path().join(page)).unwrap();
        assert_eq!(
            home.desk(&["record", "--answered"]),
            "1 brain page is written or unchanged.\n"
        );
        assert!(has(&home, page), "{desk}");
        let said = read(&home, "beads/lamps-1/comments");
        assert!(
            said.starts_with("L1 is answered, and kept from chats"),
            "{said}"
        );
    }
}
