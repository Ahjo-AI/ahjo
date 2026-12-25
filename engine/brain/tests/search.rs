//! Search over made-up brains, through the engine's own interface.

use std::path::Path;
use std::time::{Duration, Instant};

use ahjo_brain_engine::{Brain, Places, Results, Search};

struct Home(tempfile::TempDir);

impl Home {
    fn new(pages: &[(&str, &str)]) -> Home {
        let home = Home(tempfile::tempdir().unwrap());
        std::fs::create_dir(home.places().pages).unwrap();
        for (path, text) in pages {
            home.write(path, text);
        }
        home
    }

    fn places(&self) -> Places {
        let at = |name| self.0.path().join(name);
        Places {
            pages: at("pages"),
            sources: at("sources"),
            index: at("index"),
            model: None,
            policy: String::new(),
        }
    }

    fn write(&self, path: &str, text: &str) {
        let file = self.places().pages.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn open(&self) -> Brain {
        let brain = Brain::open(&self.places()).unwrap();
        brain.caught_up();
        brain
    }
}

fn search(brain: &Brain, words: &str) -> Results {
    let words = words.to_owned();
    let asked = Search {
        words,
        ..Search::default()
    };
    brain.search(&asked).unwrap()
}

fn slugs(brain: &Brain, words: &str) -> Vec<String> {
    let found = search(brain, words).found;
    found.iter().map(|one| one.page.slug.clone()).collect()
}

/// Waits for what the index hears of by itself.
fn until(what: &str, is_so: impl Fn() -> bool) {
    let started = Instant::now();
    while !is_so() {
        assert!(started.elapsed() < Duration::from_secs(60), "{what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn what_is_written_outside_is_found_and_what_is_deleted_is_gone() {
    let home = Home::new(&[("a/oak.md", "# Oak\n\nHeavy planks.\n")]);
    let brain = home.open();
    assert_eq!(slugs(&brain, "planks"), ["oak"]);

    // Heard from the file system: nothing here asks the index to look.
    home.write("b/new/ash.md", "# Ash\n\nBendy planks.\n");
    until("a new page in a new folder is found", || {
        slugs(&brain, "bendy") == ["ash"]
    });
    home.write("b/new/ash.md", "# Ash\n\nSplit staves.\n");
    until("a changed page is found by its new words", || {
        slugs(&brain, "staves") == ["ash"] && slugs(&brain, "bendy").is_empty()
    });
    let pages = home.places().pages;
    std::fs::rename(pages.join("b/new/ash.md"), pages.join("a/elm.md")).unwrap();
    until("a moved page is found once, where it is", || {
        slugs(&brain, "staves") == ["elm"]
    });
    std::fs::remove_file(pages.join("a/elm.md")).unwrap();
    until("a deleted page is gone", || {
        slugs(&brain, "staves").is_empty()
    });

    // What changed while no server ran is found by the next.
    drop(brain);
    home.write("a/oak.md", "# Oak\n\nGreen acorns.\n");
    let brain = home.open();
    assert_eq!(slugs(&brain, "acorns"), ["oak"]);
    assert!(slugs(&brain, "planks").is_empty());
}

#[test]
fn an_index_that_is_gone_or_damaged_is_made_again() {
    let home = Home::new(&[("oak.md", "# Oak\n\n## Wood\n\nHeavy planks.\n")]);
    let places = home.places();
    let file = places.index.join("words.sqlite");
    drop(home.open());

    std::fs::remove_dir_all(&places.index).unwrap();
    let brain = home.open();
    assert_eq!(slugs(&brain, "planks"), ["oak"]);
    assert_eq!(search(&brain, "planks").partial, None);
    drop(brain);

    std::fs::write(
        &file,
        "not a database at all, and long enough to be read as one",
    )
    .unwrap();
    assert_eq!(slugs(&home.open(), "planks"), ["oak"]);

    // Damage that only a search meets: it says so, and the next one finds.
    let brain = home.open();
    let db = rusqlite::Connection::open(&file).unwrap();
    let root = "SELECT rootpage FROM sqlite_master WHERE name = 'section_data'";
    let (page, size): (i64, i64) = (
        db.query_row(root, [], |row| row.get(0)).unwrap(),
        (db.query_row("PRAGMA page_size", [], |row| row.get(0))).unwrap(),
    );
    (db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))).unwrap();
    drop(db);
    let mut bytes = std::fs::read(&file).unwrap();
    let from = usize::try_from((page - 1) * size).unwrap();
    bytes[from..from + usize::try_from(size).unwrap()].fill(0xff);
    std::fs::write(&file, bytes).unwrap();
    let asked = Search {
        words: "planks".into(),
        ..Search::default()
    };
    let error = brain.search(&asked).unwrap_err();
    assert_eq!(error.code, "index_failed");
    assert!(error.message.contains("being made again"), "{error}");
    brain.caught_up();
    assert_eq!(slugs(&brain, "planks"), ["oak"]);

    // Deleted under a server that runs. Files that are open go on working when
    // they are deleted, so nothing fails: the index itself sees that it is gone.
    std::fs::remove_dir_all(&places.index).unwrap();
    brain.caught_up();
    assert!(file.exists());
    assert_eq!(slugs(&brain, "planks"), ["oak"]);

    // Again, without waiting: it is made again as soon as a search
    // or a change needs it.
    std::fs::remove_dir_all(&places.index).unwrap();
    home.write("ash.md", "# Ash\n\nBendy staves.\n");
    until("a deleted index is made again", || {
        (brain
            .search(&asked)
            .is_ok_and(|results| results.found.len() == 1))
            && (brain.search(&Search {
                words: "staves".into(),
                ..Search::default()
            }))
            .is_ok_and(|results| results.found.len() == 1)
    });
    brain.caught_up();
    assert_eq!(slugs(&brain, "staves"), ["ash"]);
}

#[cfg(unix)]
#[test]
fn a_page_that_does_not_read_is_left_out_and_tried_again() {
    use std::os::unix::fs::PermissionsExt;
    let home = Home::new(&[("oak.md", "# Oak\n\nHeavy planks.\n")]);
    let brain = home.open();
    let file = home.places().pages.join("oak.md");
    let allow = |mode| std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode));
    allow(0).unwrap();
    brain.caught_up();
    assert!(slugs(&brain, "planks").is_empty() || std::fs::read(&file).is_ok());
    allow(0o644).unwrap();
    until("it is found once it reads", || {
        slugs(&brain, "planks") == ["oak"]
    });
}

#[test]
fn a_brain_weighs_its_own_pages_and_lifts_the_records_a_question_is_about() {
    let pages = [
        (
            "records/minutes/minutes-ab7.md",
            "# AB7 Sails\n\nWe chose tan canvas sails.\n",
        ),
        (
            "records/minutes/minutes-ab8.md",
            "# Anchors\n\nWe chose two anchors.\n",
        ),
        (
            "notes/canvas.md",
            "# Canvas sails\n\nHow canvas sails are cut, and canvas sewn.\n",
        ),
        ("notes/ab7.md", "# ab7 ab7 ab7\n"),
        (
            "records/heard.md",
            "# Canvas sails\n\nHow canvas sails are cut, and canvas sewn.\n",
        ),
    ];
    let home = Home::new(&pages);
    let brain = home.open();
    assert_ne!(
        slugs(&brain, "which canvas sails did we pick")[0],
        "minutes-ab7"
    );
    assert_eq!(slugs(&brain, "ab7")[0], "ab7");

    home.write(
        "brain.toml",
        "[weights]\nrecords = 0.5\n[[lifts]]\nfolder = \"records/minutes\"\n\
         when = ['(?i)\\bdid we pick\\b']\nbesides = [\"pick\", \"did\"]\nweight = 50\nnumbered = true\n",
    );
    brain.caught_up();
    assert_eq!(
        slugs(&brain, "canvas sails"),
        ["canvas", "heard", "minutes-ab7"]
    );
    let asked = search(&brain, "which canvas sails did we pick");
    assert_eq!(asked.found[0].page.slug, "minutes-ab7");
    assert!(!asked.found[0].is_weak);
    assert_eq!(slugs(&brain, "ab7")[0], "minutes-ab7");
}

#[test]
fn a_stored_source_is_searched_only_from_the_store_and_without_secrets() {
    use sha2::Digest;
    let home = Home::new(&[]);
    let store = home.places().sources.join("sha256");
    std::fs::create_dir_all(&store).unwrap();
    let hash = |text: &str| -> String {
        (sha2::Sha256::digest(text).iter())
            .map(|byte| format!("{byte:02x}"))
            .collect()
    };
    let keep = |slug: &str, hash: &str, at: &Path, text: &str| {
        let shelf = at.join(&hash[..2]);
        std::fs::create_dir_all(&shelf).unwrap();
        std::fs::write(shelf.join(format!("{hash}.txt")), text).unwrap();
        // Where the store once was: only the name counts.
        let page = format!("---\nstored: blob\nblob: /once/sha256/x/{hash}.txt\n---\n# {slug}\n");
        home.write(&format!("{slug}.md"), &page);
    };
    keep("kept", &hash("a quokka"), &store, "a quokka");
    keep("other", &"0".repeat(64), &store, "a quokka of another hash");
    let secret = "a quokka\npassword: hunter2xyz";
    keep("secret", &hash(secret), &store, secret);
    let outside = home.0.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    keep(
        "outside",
        &hash("quokka, outside"),
        &outside,
        "quokka, outside",
    );
    #[cfg(unix)]
    {
        let hash = hash("quokka, outside");
        let name = format!("{}/{hash}.txt", &hash[..2]);
        std::fs::create_dir_all(store.join(&hash[..2])).unwrap();
        std::os::unix::fs::symlink(outside.join(&name), store.join(&name)).unwrap();
    }
    assert_eq!(slugs(&home.open(), "quokka"), ["kept"]);
}

/// Pages of one made-up yard: path, kind, title, summary and text.
const YARD: &[(&str, &str, &str, &str, &str)] = &[
    (
        "boats/boats.md",
        "topic",
        "Boats",
        "How the yard builds boats",
        "Hulls, sails and what they cost.",
    ),
    (
        "boats/steaming.md",
        "note",
        "Steaming planks",
        "Oak bends after an hour in the steam box",
        "An inch of thickness needs an hour. Bend the plank at once, and clamp it until it is cold.",
    ),
    (
        "boats/caulking.md",
        "note",
        "Caulking seams",
        "Cotton and pitch keep a seam dry",
        "Drive cotton into the seam, then pour hot pitch. A dry hull takes up water for two days.",
    ),
    (
        "boats/keel-study.md",
        "research",
        "Long and short keels compared",
        "A long keel holds its course; a short one turns",
        "Six boats sailed the same course in the same wind.",
    ),
    (
        "boats/sailcloth.md",
        "note",
        "Choosing sailcloth",
        "Tan canvas lasts longer than white",
        "White canvas rots in sunlight after three summers.",
    ),
    (
        "boats/anchors.md",
        "note",
        "Anchors for mud",
        "A heavy fluke anchor holds in mud",
        "In sand a plough anchor holds better.",
    ),
    (
        "boats/launch.md",
        "note",
        "Launching on a spring tide",
        "Launch at the top of the highest tide",
        "The slipway is dry for four hours on either side.",
    ),
    (
        "boats/varnish.md",
        "note",
        "Varnish",
        "Six thin coats outlast three thick ones",
        "Sand between coats. Varnish blooms in damp air.",
    ),
    (
        "crew/crew.md",
        "topic",
        "The crew",
        "Who works at the yard and when",
        "Shifts, pay and training.",
    ),
    (
        "crew/apprentices.md",
        "note",
        "Taking on apprentices",
        "Two a year, from the spring",
        "An apprentice learns sharpening first, then planks.",
    ),
    (
        "crew/injuries.md",
        "note",
        "Injuries",
        "Most cuts happen while sharpening",
        "Gloves by the grindstone halved them.",
    ),
    (
        "crew/pay.md",
        "note",
        "Pay days",
        "Wages are paid on the last Friday",
        "Overtime is paid with the next wages.",
    ),
    (
        "crew/lunch.md",
        "note",
        "Lunch",
        "The stove is lit at eleven",
        "Soup on cold days. Nobody eats beside the pitch pot.",
    ),
    (
        "shop/shop.md",
        "topic",
        "The shop",
        "What the yard sells and to whom",
        "Prices, orders and complaints.",
    ),
    (
        "shop/prices.md",
        "note",
        "Setting prices",
        "Timber, hours and a fifth on top",
        "Oak rose by a third last winter, so a price holds for a month.",
    ),
    (
        "shop/deposits.md",
        "note",
        "Deposits",
        "A third before the keel is laid",
        "A buyer who leaves loses the deposit.",
    ),
    (
        "shop/complaints.md",
        "research",
        "Why buyers complain",
        "Late delivery comes before leaks",
        "Forty letters were read and sorted.",
    ),
    (
        "shop/insurance.md",
        "note",
        "Insurance",
        "Fire costs more than flood",
        "The steam box doubles the premium.",
    ),
    (
        "tools/tools.md",
        "topic",
        "Tools",
        "What hangs on the wall and how it is kept",
        "Planes, saws, adzes.",
    ),
    (
        "tools/sharpening.md",
        "note",
        "Sharpening a plane",
        "Twenty five degrees, then a fine stone",
        "Draw the iron backwards. Strop it on leather.",
    ),
    (
        "tools/steam-box.md",
        "note",
        "The steam box",
        "A long box, a kettle and a fire",
        "It reaches heat in forty minutes and burns offcuts.",
    ),
    (
        "tools/adze.md",
        "note",
        "The adze",
        "Used for hollowing and for nothing else",
        "Stand astride the timber and swing low.",
    ),
];

/// What is asked, and the page that answers it; none for what no page does.
const QUESTIONS: &[(&str, &str)] = &[
    ("steam oak planks", "steaming"),
    (
        "how long does a plank need to steam before it bends",
        "steaming",
    ),
    ("keep water out of a seam", "caulking"),
    ("long keel or short keel", "keel-study"),
    ("which canvas lasts longest in the sun", "sailcloth"),
    ("anchor in sand", "anchors"),
    ("when to launch a boat", "launch"),
    ("varnish coats", "varnish"),
    ("what does an apprentice learn first", "apprentices"),
    ("how do people cut themselves", "injuries"),
    ("when are wages paid", "pay"),
    ("overtime", "pay"),
    ("price of oak this winter", "prices"),
    ("buyer leaves before the boat is done", "deposits"),
    ("late delivery complaints", "complaints"),
    ("insurnace premium", "insurance"),
    ("sharpen a plane iron", "sharpening"),
    ("how hot does the steam box get", "steam-box"),
    ("what is the adze for", "adze"),
    ("who builds boats", "boats"),
    ("timber got more expensive", "prices"),
    ("protect your hands at the grindstone", "injuries"),
    ("money up front", "deposits"),
    ("what hurts the crew", "injuries"),
    ("boat will not turn", "keel-study"),
    ("shiny finish in wet weather", "varnish"),
    ("where do offcuts go", "steam-box"),
    ("who do we sell to", "shop"),
    ("satellite radio licence", ""),
    ("company tax return", ""),
];

/// Questions in words that their pages do not use.
const MEANT: &[(&str, &str)] = &[
    ("when do I get my money at the end of the month?", "pay"),
    ("what makes our customers angry with us?", "complaints"),
    (
        "how do we keep the hull from leaking at the joints?",
        "caulking",
    ),
    (
        "what should I do before cutting wood with a blunt blade?",
        "sharpening",
    ),
    ("how do I make a straight board curved?", "steaming"),
    (
        "which ship is the easiest to steer in a straight line?",
        "keel-study",
    ),
    (
        "what stops the vessel from drifting away at night?",
        "anchors",
    ),
    (
        "how do we take on young people who want to learn the trade?",
        "apprentices",
    ),
    ("where do the workers eat at noon?", "lunch"),
    ("how much does the customer pay in advance?", "deposits"),
    (
        "what does it cost us to be covered against a blaze?",
        "insurance",
    ),
    (
        "how do I get a glossy surface that survives the rain?",
        "varnish",
    ),
];

fn yard() -> Home {
    let home = Home::new(&[]);
    for (path, kind, title, summary, text) in YARD {
        let page = format!("---\nkind: {kind}\nsummary: \"{summary}\"\n---\n# {title}\n\n{text}\n");
        home.write(&format!("yard/{path}"), &page);
    }
    home
}

/// With the model that ships: `AHJO_BRAIN_MODEL` is the folder that
/// `scripts/brain-model` filled, which CI sets.
#[test]
fn questions_find_the_page_that_means_what_they_ask() {
    let Some(model) = std::env::var_os("AHJO_BRAIN_MODEL") else {
        eprintln!("skipped: AHJO_BRAIN_MODEL names no folder");
        return;
    };
    let home = yard();
    let by_word = home.open();
    let first = |brain: &Brain| {
        let place = |(question, answer): &(&str, &str)| {
            slugs(brain, question)
                .iter()
                .position(|slug| slug == answer)
        };
        let places: Vec<_> = MEANT.iter().map(place).collect();
        let within = |most| {
            let is_within = |place: &&Option<usize>| place.is_some_and(|at| at < most);
            places.iter().filter(is_within).count()
        };
        (within(1), within(3))
    };
    let words_alone = first(&by_word);
    drop(by_word);
    let places = Places {
        model: Some(model.into()),
        policy: String::new(),
        ..home.places()
    };
    let brain = Brain::open(&places).unwrap();
    until("every page has its vectors", || {
        assert_eq!(brain.meaning_fault(), None);
        search(&brain, MEANT[0].0).not_by_meaning.is_none()
    });
    // Raise these when the ranking gets better; never lower them to pass.
    assert_eq!((words_alone, first(&brain)), ((3, 4), (7, 10)));
}

#[test]
fn questions_find_the_page_that_answers_them() {
    let home = yard();
    let brain = home.open();
    let (mut first, mut five, mut missed) = (0, 0, Vec::new());
    for (question, answer) in QUESTIONS {
        let results = search(&brain, question);
        if answer.is_empty() {
            assert!(results.found.iter().all(|one| one.is_weak), "{question}");
            continue;
        }
        let place = (results.found.iter()).position(|one| one.page.slug == *answer);
        first += usize::from(place == Some(0));
        five += usize::from(place.is_some_and(|place| place < 5));
        if place != Some(0) {
            missed.push((question, place));
        }
    }
    // Raise these when the ranking gets better; never lower them to pass.
    assert_eq!((first, five), (24, 26), "{missed:?}");
}

/// One that went on would meet the files of an index made since.
#[cfg(target_os = "linux")]
#[test]
fn a_closed_brain_holds_its_index_open_no_more() {
    let words: Vec<String> = (0..20_000).map(|number| format!("plank{number}")).collect();
    let home = Home::new(&[("oak.md", &format!("# Oak\n\n{}\n", words.join(" ")))]);
    let index = home.places().index;
    for turn in 0..20 {
        drop(home.open());
        let open: Vec<_> = (std::fs::read_dir("/proc/self/fd").unwrap())
            .filter_map(|fd| std::fs::read_link(fd.ok()?.path()).ok())
            .filter(|file| file.starts_with(&index))
            .collect();
        assert!(open.is_empty(), "{open:?} after {turn}");
    }
}

#[test]
fn what_is_found_is_named_without_the_backslashes_of_its_marks() {
    // Among shorter pages, so that its section is what is found.
    let long = "Rope is laid from yarns in a long walk.\n\n".repeat(200);
    let page = format!("# \\# Rope\n\n{long}## \\[Loose\\] ends\n\nWhip \\*every\\* strand.\n");
    let home = Home::new(&[("a/rope.md", &page)]);
    for n in 0..20 {
        let other = format!(
            "# Sail {n}\n\n## Cloth\n\n{}\n",
            "Flax is sewn. ".repeat(20)
        );
        home.write(&format!("b/sail-{n}.md"), &other);
    }
    let found = search(&home.open(), "strand").found;
    assert_eq!(found[0].page.title, "# Rope");
    assert_eq!(found[0].section.as_deref(), Some("[Loose] ends"));
    assert!(found[0].excerpt.contains("*every*"), "{}", found[0].excerpt);
}
